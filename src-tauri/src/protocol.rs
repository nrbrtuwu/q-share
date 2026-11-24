//! Custom protocols. Paths never come from the page; ids are looked up in the cache.
//! - `thumb://` serves thumbnails (http://thumb.localhost/{id} in WebView2).
//! - `clip://` streams clips for the player with Range support
//!   (http://clip.localhost/{id}).

use qshare_core::range::{parse_range, RangeReq};
use tauri::http::{Request, Response, StatusCode};
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};

use crate::state::AppState;
use crate::stream::{ClipStream, BLOCK};

/// Largest response; long sequential reads arrive in few big pieces.
const MAX_RESPONSE: u64 = 4 << 20;

fn mime_for(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        _ => "application/octet-stream",
    }
}

pub fn clip<R: Runtime>(ctx: UriSchemeContext<'_, R>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    let app = ctx.app_handle().clone();
    let id = request.uri().path().trim_start_matches('/').parse::<i64>().ok();
    let range = request.headers().get("range").and_then(|v| v.to_str().ok()).map(String::from);
    tauri::async_runtime::spawn(async move {
        let resp = serve_clip(&app, id, range.as_deref()).await.unwrap_or_else(|code| status(code));
        responder.respond(resp);
    });
}

async fn serve_clip<R: Runtime>(
    app: &tauri::AppHandle<R>,
    id: Option<i64>,
    range: Option<&str>,
) -> Result<Response<Vec<u8>>, StatusCode> {
    let id = id.ok_or(StatusCode::BAD_REQUEST)?;
    let row = app
        .state::<AppState>()
        .db
        .lock()
        .unwrap()
        .get(id)
        .ok()
        .flatten()
        .ok_or(StatusCode::NOT_FOUND)?;
    let t0 = std::time::Instant::now();
    let stream = {
        let state = app.state::<AppState>();
        let mut slot = state.stream.lock().unwrap();
        match slot.as_ref() {
            Some(s) if s.id == id && s.path.to_string_lossy() == row.path && s.len == row.size as u64 => s.clone(),
            _ => {
                let s = ClipStream::open(id, row.path.clone().into()).map_err(|_| StatusCode::NOT_FOUND)?;
                *slot = Some(s.clone());
                s
            }
        }
    };
    let len = stream.len;
    let debug = std::env::var_os("QSHARE_DEBUG").is_some();

    let (start, end) = match parse_range(range, len) {
        RangeReq::Full => (0, len.saturating_sub(1)),
        RangeReq::Bytes(s, e) => (s, e),
        RangeReq::Unsatisfiable => {
            return Ok(Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header("Content-Range", format!("bytes */{len}"))
                .body(Vec::new())
                .expect("valid response"));
        }
    };
    if len == 0 {
        return Err(StatusCode::NO_CONTENT);
    }
    // Start read-ahead first, then answer with the first block plus whatever
    // follows it in the cache (up to MAX_RESPONSE).
    let b = start / BLOCK;
    stream.note_request(start, start); // mark this position so read-ahead for it is kept
    stream.read_ahead(b);
    let (end, buf) = stream
        .read_span(start, end, MAX_RESPONSE)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    stream.note_request(start, end + 1);
    stream.read_ahead(end / BLOCK);
    let n = buf.len();
    if debug {
        eprintln!("clip {id} req={:?} served {start}-{end} ({} KB) in {} ms", range, n / 1024, t0.elapsed().as_millis());
    }

    // Always answer 206 so the player knows it can seek.
    Ok(Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header("Content-Type", mime_for(&row.path))
        .header("Accept-Ranges", "bytes")
        .header("Content-Range", format!("bytes {start}-{end}/{len}"))
        .header("Content-Length", n.to_string())
        .header("Cache-Control", "no-store")
        .body(buf)
        .expect("valid response"))
}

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
