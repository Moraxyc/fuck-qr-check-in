use std::{sync::Arc, time::Duration};

use axum::{
    Json,
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::StatusCode,
    response::IntoResponse,
};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;

use crate::room::{
    CreateRoomError, PublishError, PublishOutcome, Room, RoomEvent, RoomManager, RoomStatus,
};

const AUTH_TIMEOUT: Duration = Duration::from_secs(5);
const PING_INTERVAL: Duration = Duration::from_secs(25);

#[derive(Clone)]
pub struct AppState {
    pub rooms: Arc<RoomManager>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CreateRoomResponse {
    pub id: String,
    pub token: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct ErrorBody {
    error: &'static str,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum HostInbound {
    Auth { token: String },
    Qr { text: String },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ServerOutbound {
    Authed {
        room_id: String,
        viewers: usize,
        latest_seq: Option<u64>,
    },
    Ack {
        seq: u64,
        changed: bool,
    },
    Qr {
        seq: u64,
        svg: String,
        updated_at_ms: u64,
    },
    Status {
        viewers: usize,
        host_online: bool,
    },
    Error {
        code: &'static str,
        message: String,
    },
}

pub async fn create_room(State(state): State<AppState>) -> impl IntoResponse {
    match state.rooms.create_room() {
        Ok(created) => (
            StatusCode::CREATED,
            Json(CreateRoomResponse {
                id: created.id,
                token: created.token,
            }),
        )
            .into_response(),
        Err(CreateRoomError::LimitReached) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(ErrorBody {
                error: "room limit reached",
            }),
        )
            .into_response(),
    }
}

pub async fn ws_host(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    let room = state.rooms.get(&id);
    ws.on_upgrade(move |socket| handle_host_socket(socket, room))
}

pub async fn ws_view(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    let room = state.rooms.get(&id);
    ws.on_upgrade(move |socket| handle_view_socket(socket, room))
}

async fn send_json<S>(sink: &mut S, payload: &ServerOutbound) -> bool
where
    S: SinkExt<Message> + Unpin,
{
    let Ok(text) = serde_json::to_string(payload) else {
        return false;
    };
    sink.send(Message::Text(text.into())).await.is_ok()
}

async fn handle_host_socket(socket: WebSocket, room: Option<Arc<Room>>) {
    let (mut sink, mut stream) = socket.split();

    let Some(room) = room else {
        let _ = send_json(
            &mut sink,
            &ServerOutbound::Error {
                code: "not_found",
                message: "room does not exist".to_string(),
            },
        )
        .await;
        let _ = sink.send(Message::Close(None)).await;
        return;
    };

    let auth_token = match tokio::time::timeout(AUTH_TIMEOUT, next_text_message(&mut stream)).await
    {
        Ok(Some(raw)) => match serde_json::from_str::<HostInbound>(&raw) {
            Ok(HostInbound::Auth { token }) => token,
            _ => {
                let _ = send_json(
                    &mut sink,
                    &ServerOutbound::Error {
                        code: "unauthorized",
                        message: "first message must be auth".to_string(),
                    },
                )
                .await;
                let _ = sink.send(Message::Close(None)).await;
                return;
            }
        },
        _ => {
            let _ = send_json(
                &mut sink,
                &ServerOutbound::Error {
                    code: "unauthorized",
                    message: "authentication timed out".to_string(),
                },
            )
            .await;
            let _ = sink.send(Message::Close(None)).await;
            return;
        }
    };

    let Some((host_guard, mut replaced_rx, status, latest_seq)) = room.attach_host(&auth_token)
    else {
        let _ = send_json(
            &mut sink,
            &ServerOutbound::Error {
                code: "unauthorized",
                message: "invalid room token".to_string(),
            },
        )
        .await;
        let _ = sink.send(Message::Close(None)).await;
        return;
    };

    let mut events_rx = room.subscribe_events();
    let mut last_viewers = status.viewers;

    if !send_json(
        &mut sink,
        &ServerOutbound::Authed {
            room_id: room.id().to_string(),
            viewers: status.viewers,
            latest_seq,
        },
    )
    .await
    {
        return;
    }

    let mut ping = tokio::time::interval(PING_INTERVAL);
    ping.tick().await;

    loop {
        tokio::select! {
            _ = &mut replaced_rx => {
                let _ = send_json(
                    &mut sink,
                    &ServerOutbound::Error {
                        code: "replaced",
                        message: "another host session connected".to_string(),
                    },
                )
                .await;
                let _ = sink.send(Message::Close(None)).await;
                break;
            }
            _ = ping.tick() => {
                if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            event = events_rx.recv() => {
                match event {
                    Ok(ev) => match ev.as_ref() {
                        RoomEvent::Status(st) if st.viewers != last_viewers => {
                            last_viewers = st.viewers;
                            if !send_json(
                                &mut sink,
                                &ServerOutbound::Status {
                                    viewers: st.viewers,
                                    host_online: st.host_online,
                                },
                            )
                            .await
                            {
                                break;
                            }
                        }
                        RoomEvent::Closed => {
                            let _ = send_json(
                                &mut sink,
                                &ServerOutbound::Error {
                                    code: "room_closed",
                                    message: "room closed".to_string(),
                                },
                            )
                            .await;
                            let _ = sink.send(Message::Close(None)).await;
                            break;
                        }
                        _ => {}
                    },
                    Err(RecvError::Lagged(_)) => {
                        let st = room.status();
                        if st.viewers != last_viewers {
                            last_viewers = st.viewers;
                            if !send_json(
                                &mut sink,
                                &ServerOutbound::Status {
                                    viewers: st.viewers,
                                    host_online: st.host_online,
                                },
                            )
                            .await
                            {
                                break;
                            }
                        }
                    }
                    Err(RecvError::Closed) => break,
                }
            }
            msg = stream.next() => {
                match msg {
                    Some(Ok(Message::Text(raw))) => {
                        match serde_json::from_str::<HostInbound>(&raw) {
                            Ok(HostInbound::Qr { text }) => {
                                match room.publish_qr(host_guard.generation(), &text) {
                                    Ok(PublishOutcome::Updated(frame)) => {
                                        if !send_json(
                                            &mut sink,
                                            &ServerOutbound::Ack {
                                                seq: frame.seq,
                                                changed: true,
                                            },
                                        )
                                        .await
                                        {
                                            break;
                                        }
                                    }
                                    Ok(PublishOutcome::Unchanged(frame)) => {
                                        if !send_json(
                                            &mut sink,
                                            &ServerOutbound::Ack {
                                                seq: frame.seq,
                                                changed: false,
                                            },
                                        )
                                        .await
                                        {
                                            break;
                                        }
                                    }
                                    Ok(PublishOutcome::StaleHost) => break,
                                    Err(PublishError::Qr(err)) => {
                                        if !send_json(
                                            &mut sink,
                                            &ServerOutbound::Error {
                                                code: "invalid_qr",
                                                message: err.to_string(),
                                            },
                                        )
                                        .await
                                        {
                                            break;
                                        }
                                    }
                                }
                            }
                            Ok(HostInbound::Auth { .. }) => {
                                if !send_json(
                                    &mut sink,
                                    &ServerOutbound::Error {
                                        code: "bad_request",
                                        message: "already authenticated".to_string(),
                                    },
                                )
                                .await
                                {
                                    break;
                                }
                            }
                            Err(_) => {
                                if !send_json(
                                    &mut sink,
                                    &ServerOutbound::Error {
                                        code: "bad_request",
                                        message: "invalid message format".to_string(),
                                    },
                                )
                                .await
                                {
                                    break;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Pong(_))) | Some(Ok(Message::Ping(_))) => {}
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(Message::Binary(_))) => {}
                }
            }
        }
    }
}

async fn handle_view_socket(socket: WebSocket, room: Option<Arc<Room>>) {
    let (mut sink, mut stream) = socket.split();

    let Some(room) = room else {
        let _ = send_json(
            &mut sink,
            &ServerOutbound::Error {
                code: "not_found",
                message: "room does not exist".to_string(),
            },
        )
        .await;
        let _ = sink.send(Message::Close(None)).await;
        return;
    };

    let (_viewer_guard, mut events_rx, initial_status, initial_frame) = room.attach_viewer();
    let mut last_status = initial_status;
    let mut last_seq: u64 = 0;

    if !send_json(
        &mut sink,
        &ServerOutbound::Status {
            viewers: initial_status.viewers,
            host_online: initial_status.host_online,
        },
    )
    .await
    {
        return;
    }

    if let Some(frame) = initial_frame {
        last_seq = frame.seq;
        if !send_json(
            &mut sink,
            &ServerOutbound::Qr {
                seq: frame.seq,
                svg: frame.svg.clone(),
                updated_at_ms: frame.updated_at_ms,
            },
        )
        .await
        {
            return;
        }
    }

    let mut ping = tokio::time::interval(PING_INTERVAL);
    ping.tick().await;

    loop {
        tokio::select! {
            _ = ping.tick() => {
                if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
            event = events_rx.recv() => {
                match event {
                    Ok(ev) => match ev.as_ref() {
                        RoomEvent::Qr(frame) if frame.seq > last_seq => {
                            last_seq = frame.seq;
                            if !send_json(
                                &mut sink,
                                &ServerOutbound::Qr {
                                    seq: frame.seq,
                                    svg: frame.svg.clone(),
                                    updated_at_ms: frame.updated_at_ms,
                                },
                            )
                            .await
                            {
                                break;
                            }
                        }
                        RoomEvent::Status(st) if *st != last_status => {
                            last_status = *st;
                            if !send_json(
                                &mut sink,
                                &ServerOutbound::Status {
                                    viewers: st.viewers,
                                    host_online: st.host_online,
                                },
                            )
                            .await
                            {
                                break;
                            }
                        }
                        RoomEvent::Closed => {
                            let _ = send_json(
                                &mut sink,
                                &ServerOutbound::Error {
                                    code: "room_closed",
                                    message: "room expired and closed".to_string(),
                                },
                            )
                            .await;
                            let _ = sink.send(Message::Close(None)).await;
                            break;
                        }
                        _ => {}
                    },
                    Err(RecvError::Lagged(_)) => {
                        // Fast-changing QR codes only need the freshest frame on lag recovery.
                        if !sync_latest_state(&mut sink, &room, &mut last_status, &mut last_seq).await {
                            break;
                        }
                    }
                    Err(RecvError::Closed) => break,
                }
            }
            msg = stream.next() => {
                match msg {
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                    _ => {}
                }
            }
        }
    }
}

async fn sync_latest_state<S>(
    sink: &mut S,
    room: &Room,
    last_status: &mut RoomStatus,
    last_seq: &mut u64,
) -> bool
where
    S: SinkExt<Message> + Unpin,
{
    let st = room.status();
    if st != *last_status {
        *last_status = st;
        if !send_json(
            sink,
            &ServerOutbound::Status {
                viewers: st.viewers,
                host_online: st.host_online,
            },
        )
        .await
        {
            return false;
        }
    }
    if let Some(frame) = room.latest_frame()
        && frame.seq > *last_seq
    {
        *last_seq = frame.seq;
        if !send_json(
            sink,
            &ServerOutbound::Qr {
                seq: frame.seq,
                svg: frame.svg.clone(),
                updated_at_ms: frame.updated_at_ms,
            },
        )
        .await
        {
            return false;
        }
    }
    true
}

async fn next_text_message<S>(stream: &mut S) -> Option<String>
where
    S: StreamExt<Item = Result<Message, axum::Error>> + Unpin,
{
    while let Some(item) = stream.next().await {
        match item {
            Ok(Message::Text(text)) => return Some(text.to_string()),
            Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => continue,
            _ => return None,
        }
    }
    None
}
