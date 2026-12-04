use axum::{
    body::Body,
    http::{Request, StatusCode, header},
};
use fuck_qr_check_in::{
    build_router_with_state,
    room::{RoomConfig, RoomManager},
    ws::AppState,
};
use http_body_util::BodyExt;
use tower::ServiceExt;

#[tokio::test]
async fn serves_index_host_view_and_embedded_jsqr() {
    let rooms = RoomManager::new(RoomConfig::default());
    let created = rooms.create_room().unwrap();
    let app = build_router_with_state(AppState { rooms });

    // Home page
    let res = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&body).contains("Start Sharing"));

    // Existing room host & viewer pages return 200
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/s/{}", created.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/{}", created.id))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // Missing room returns 404 with viewer page fallback
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/missing1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // Embedded jsQR asset
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/assets/jsqr.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()[header::CACHE_CONTROL]
            .to_str()
            .unwrap()
            .contains("immutable")
    );
    let js = res.into_body().collect().await.unwrap().to_bytes();
    assert!(js.len() > 100_000);

    // Favicon does not hit viewer route
    let res = app
        .oneshot(
            Request::builder()
                .uri("/favicon.ico")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
}
