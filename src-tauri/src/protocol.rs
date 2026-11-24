//! `thumb://` serves table thumbnails by clip id (http://thumb.localhost/{id} in WebView2).
//! Paths never come from the page; the id is looked up in the cache.

use tauri::http::{Request, Response, StatusCode};
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};

use crate::state::AppState;

fn status(code: StatusCode) -> Response<Vec<u8>> {
    Response::builder().status(code).body(Vec::new()).expect("valid response")
}

pub fn thumb<R: Runtime>(ctx: UriSchemeContext<'_, R>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    let app = ctx.app_handle().clone();
    let id = request.uri().path().trim_start_matches('/').parse::<i64>().ok();
    tauri::async_runtime::spawn(async move {
        let Some(id) = id else {
            responder.respond(status(StatusCode::BAD_REQUEST));
            return;
        };
        let path = app.state::<AppState>().db.lock().unwrap().thumb_path(id).ok().flatten();
        let Some(path) = path else {
            responder.respond(status(StatusCode::NOT_FOUND));
            return;
        };
        match tokio::fs::read(&path).await {
            Ok(bytes) => responder.respond(
                Response::builder()
                    .header("Content-Type", "image/jpeg")
                    .header("Cache-Control", "max-age=31536000, immutable")
                    .body(bytes)
                    .expect("valid response"),
            ),
            Err(_) => responder.respond(status(StatusCode::NOT_FOUND)),
        }
    });
}
