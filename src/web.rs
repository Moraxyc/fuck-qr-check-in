use axum::{
    extract::{Path, State},
    http::{HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
};

use crate::ws::AppState;

const INDEX_HTML: &str = include_str!("../static/index.html");
const HOST_HTML: &str = include_str!("../static/host.html");
const VIEW_HTML: &str = include_str!("../static/view.html");
const JSQR_JS: &[u8] = include_bytes!("../static/vendor/jsqr.js");

fn html_response(status: StatusCode, body: &'static str) -> Response {
    let mut res = (status, Html(body)).into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

pub async fn index_page() -> Response {
    html_response(StatusCode::OK, INDEX_HTML)
}

pub async fn host_page(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let status = if state.rooms.get(&id).is_some() {
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    };
    html_response(status, HOST_HTML)
}

pub async fn view_page(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let status = if state.rooms.get(&id).is_some() {
        StatusCode::OK
    } else {
        StatusCode::NOT_FOUND
    };
    html_response(status, VIEW_HTML)
}

pub async fn jsqr_asset() -> Response {
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/javascript; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            ),
        ],
        JSQR_JS,
    )
        .into_response()
}

pub async fn favicon() -> StatusCode {
    StatusCode::NO_CONTENT
}
