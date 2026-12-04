pub mod qr;
pub mod room;
pub mod web;
pub mod ws;

use axum::{
    Router,
    routing::{get, post},
};

use crate::{
    room::{RoomConfig, RoomManager},
    ws::AppState,
};

pub fn build_router() -> Router {
    let state = AppState {
        rooms: RoomManager::new(RoomConfig::default()),
    };
    build_router_with_state(state)
}

pub fn build_router_with_state(state: AppState) -> Router {
    Router::new()
        .route("/", get(web::index_page))
        .route("/favicon.ico", get(web::favicon))
        .route("/healthz", get(healthz))
        .route("/assets/jsqr.js", get(web::jsqr_asset))
        .route("/api/rooms", post(ws::create_room))
        .route("/ws/host/{id}", get(ws::ws_host))
        .route("/ws/view/{id}", get(ws::ws_view))
        .route("/s/{id}", get(web::host_page))
        .route("/{id}", get(web::view_page))
        .with_state(state)
}

async fn healthz() -> &'static str {
    "ok"
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    #[tokio::test]
    async fn healthz_returns_ok() {
        let app = build_router();
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/healthz")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], b"ok");
    }
}
