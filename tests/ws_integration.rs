use std::{net::SocketAddr, sync::Arc, time::Duration};

use axum::{
    body::Body,
    http::{Method, Request, StatusCode},
};
use fuck_qr_check_in::{
    build_router_with_state,
    room::{RoomConfig, RoomManager},
    ws::{AppState, CreateRoomResponse},
};
use futures_util::{SinkExt, StreamExt};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tower::ServiceExt;

async fn spawn_server(config: RoomConfig) -> (SocketAddr, Arc<RoomManager>) {
    let rooms = RoomManager::new(config);
    let app = build_router_with_state(AppState {
        rooms: Arc::clone(&rooms),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (addr, rooms)
}

async fn next_json<S>(stream: &mut S) -> Value
where
    S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match stream
                .next()
                .await
                .expect("stream ended")
                .expect("ws error")
            {
                Message::Text(text) => return serde_json::from_str(&text).unwrap(),
                Message::Ping(_) | Message::Pong(_) => continue,
                other => panic!("unexpected ws message: {other:?}"),
            }
        }
    })
    .await
    .expect("timed out waiting for ws json")
}

#[tokio::test]
async fn create_room_api_returns_id_and_token() {
    let rooms = RoomManager::new(RoomConfig::default());
    let app = build_router_with_state(AppState { rooms });

    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/rooms")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let created: CreateRoomResponse = serde_json::from_slice(&body).unwrap();
    assert_eq!(created.id.len(), 8);
    assert_eq!(created.token.len(), 43);
}

#[tokio::test]
async fn host_rejects_bad_token_and_missing_room() {
    let (addr, rooms) = spawn_server(RoomConfig::default()).await;
    let created = rooms.create_room().unwrap();

    let (mut bad_ws, _) = connect_async(format!("ws://{addr}/ws/host/{}", created.id))
        .await
        .unwrap();
    bad_ws
        .send(Message::Text(
            json!({ "type": "auth", "token": "wrong-token" })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let msg = next_json(&mut bad_ws).await;
    assert_eq!(msg["type"], "error");
    assert_eq!(msg["code"], "unauthorized");

    let (mut missing_ws, _) = connect_async(format!("ws://{addr}/ws/host/no_such_id"))
        .await
        .unwrap();
    let msg = next_json(&mut missing_ws).await;
    assert_eq!(msg["type"], "error");
    assert_eq!(msg["code"], "not_found");
}

#[tokio::test]
async fn host_broadcasts_deduped_qr_to_existing_and_late_viewers() {
    let (addr, rooms) = spawn_server(RoomConfig::default()).await;
    let created = rooms.create_room().unwrap();

    // Viewer 1 connects before host arrives.
    let (mut v1, _) = connect_async(format!("ws://{addr}/ws/view/{}", created.id))
        .await
        .unwrap();
    let v1_status = next_json(&mut v1).await;
    assert_eq!(v1_status["type"], "status");
    assert_eq!(v1_status["viewers"], 1);
    assert_eq!(v1_status["host_online"], false);

    // Host connects and authenticates.
    let (mut host, _) = connect_async(format!("ws://{addr}/ws/host/{}", created.id))
        .await
        .unwrap();
    host.send(Message::Text(
        json!({ "type": "auth", "token": created.token })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let authed = next_json(&mut host).await;
    assert_eq!(authed["type"], "authed");
    assert_eq!(authed["viewers"], 1);
    assert!(authed["latest_seq"].is_null());

    // Viewer 1 observes host coming online.
    let v1_online = next_json(&mut v1).await;
    assert_eq!(v1_online["type"], "status");
    assert_eq!(v1_online["host_online"], true);

    // Host sends first QR payload.
    host.send(Message::Text(
        json!({ "type": "qr", "text": "checkin://token-1" })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let ack1 = next_json(&mut host).await;
    assert_eq!(ack1, json!({ "type": "ack", "seq": 1, "changed": true }));

    let v1_qr1 = next_json(&mut v1).await;
    assert_eq!(v1_qr1["type"], "qr");
    assert_eq!(v1_qr1["seq"], 1);
    assert!(v1_qr1["svg"].as_str().unwrap().contains("<svg"));

    // Duplicate payload produces changed=false and does not spam viewers.
    host.send(Message::Text(
        json!({ "type": "qr", "text": "checkin://token-1" })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let ack_dup = next_json(&mut host).await;
    assert_eq!(
        ack_dup,
        json!({ "type": "ack", "seq": 1, "changed": false })
    );

    // Late viewer 2 immediately receives status + latest QR frame.
    let (mut v2, _) = connect_async(format!("ws://{addr}/ws/view/{}", created.id))
        .await
        .unwrap();
    let v2_status = next_json(&mut v2).await;
    assert_eq!(v2_status["type"], "status");
    assert_eq!(v2_status["viewers"], 2);
    assert_eq!(v2_status["host_online"], true);

    let v2_qr = next_json(&mut v2).await;
    assert_eq!(v2_qr["type"], "qr");
    assert_eq!(v2_qr["seq"], 1);
    assert_eq!(v2_qr["svg"], v1_qr1["svg"]);

    // Host and viewer 1 receive updated viewer count.
    let host_status = next_json(&mut host).await;
    assert_eq!(host_status["type"], "status");
    assert_eq!(host_status["viewers"], 2);

    let v1_v2_joined = next_json(&mut v1).await;
    assert_eq!(v1_v2_joined["type"], "status");
    assert_eq!(v1_v2_joined["viewers"], 2);

    // Host pushes rotated QR; both viewers receive seq 2.
    host.send(Message::Text(
        json!({ "type": "qr", "text": "checkin://token-2" })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let ack2 = next_json(&mut host).await;
    assert_eq!(ack2, json!({ "type": "ack", "seq": 2, "changed": true }));

    let v1_qr2 = next_json(&mut v1).await;
    let v2_qr2 = next_json(&mut v2).await;
    assert_eq!(v1_qr2["seq"], 2);
    assert_eq!(v2_qr2["seq"], 2);
    assert_ne!(v1_qr2["svg"], v1_qr1["svg"]);
}

#[tokio::test]
async fn new_host_replaces_old_host_and_expired_room_notifies_viewers() {
    let (addr, rooms) = spawn_server(RoomConfig {
        idle_ttl: Duration::from_millis(20),
        ..Default::default()
    })
    .await;
    let created = rooms.create_room().unwrap();

    let (mut host1, _) = connect_async(format!("ws://{addr}/ws/host/{}", created.id))
        .await
        .unwrap();
    host1
        .send(Message::Text(
            json!({ "type": "auth", "token": created.token })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    assert_eq!(next_json(&mut host1).await["type"], "authed");

    let (mut host2, _) = connect_async(format!("ws://{addr}/ws/host/{}", created.id))
        .await
        .unwrap();
    host2
        .send(Message::Text(
            json!({ "type": "auth", "token": created.token })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    assert_eq!(next_json(&mut host2).await["type"], "authed");

    let replaced = next_json(&mut host1).await;
    assert_eq!(replaced["type"], "error");
    assert_eq!(replaced["code"], "replaced");

    // Viewer connects, host2 disconnects, room expires and notifies viewer.
    let (mut viewer, _) = connect_async(format!("ws://{addr}/ws/view/{}", created.id))
        .await
        .unwrap();
    assert_eq!(next_json(&mut viewer).await["host_online"], true);

    host2.close(None).await.unwrap();
    assert_eq!(next_json(&mut viewer).await["host_online"], false);

    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(rooms.prune_expired(), 1);

    let closed = next_json(&mut viewer).await;
    assert_eq!(closed["type"], "error");
    assert_eq!(closed["code"], "room_closed");
}

#[tokio::test]
async fn slow_viewer_recovers_latest_qr_after_broadcast_lag() {
    let (addr, rooms) = spawn_server(RoomConfig {
        channel_capacity: 2,
        ..Default::default()
    })
    .await;
    let created = rooms.create_room().unwrap();

    let (mut host, _) = connect_async(format!("ws://{addr}/ws/host/{}", created.id))
        .await
        .unwrap();
    host.send(Message::Text(
        json!({ "type": "auth", "token": created.token })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    assert_eq!(next_json(&mut host).await["type"], "authed");

    let (mut viewer, _) = connect_async(format!("ws://{addr}/ws/view/{}", created.id))
        .await
        .unwrap();
    assert_eq!(next_json(&mut viewer).await["type"], "status");
    // Drain the viewer-joined status notification on the host socket.
    assert_eq!(next_json(&mut host).await["viewers"], 1);

    // Push far more frames than channel_capacity without draining the viewer socket.
    for i in 1..=10 {
        host.send(Message::Text(
            json!({ "type": "qr", "text": format!("rotating-code-{i}") })
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let ack = next_json(&mut host).await;
        assert_eq!(ack, json!({ "type": "ack", "seq": i, "changed": true }));
    }

    let mut last_seq = 0u64;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while last_seq < 10 && tokio::time::Instant::now() < deadline {
        let msg = next_json(&mut viewer).await;
        if msg["type"] == "qr" {
            last_seq = msg["seq"].as_u64().unwrap();
            assert!(msg["svg"].as_str().unwrap().contains("<svg"));
        }
    }
    assert_eq!(last_seq, 10);
}

#[tokio::test]
async fn create_room_returns_503_when_limit_reached() {
    let rooms = RoomManager::new(RoomConfig {
        max_rooms: 1,
        ..Default::default()
    });
    let app = build_router_with_state(AppState { rooms });

    let first = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/rooms")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::CREATED);

    let second = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/rooms")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::SERVICE_UNAVAILABLE);
}
