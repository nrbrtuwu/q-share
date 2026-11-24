//! File Browser client against a mock server that behaves like v2.63.23.

use base64::Engine;
use qshare_core::server::filebrowser::{permissions_from_token, FileBrowserClient};
use qshare_core::server::{Expiry, FileServer};
use qshare_core::urls::BaseUrl;
use qshare_core::Error;
use serde_json::json;
use wiremock::matchers::{body_json, header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn token(perm: serde_json::Value) -> String {
    let b64 = |v: &serde_json::Value| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string());
    let head = b64(&json!({"alg": "HS256", "typ": "JWT"}));
    let body = b64(&json!({"user": {"id": 2, "username": "clips", "perm": perm}, "exp": 9999999999u64}));
    format!("{head}.{body}.c2lnbmF0dXJl")
}

fn full_perm() -> serde_json::Value {
    json!({"admin": false, "execute": false, "create": true, "rename": false, "modify": false, "delete": true, "share": true, "download": true})
}

async fn login_mock(server: &MockServer, tok: &str, times: u64) {
    Mock::given(method("POST"))
        .and(path("/api/login"))
        .and(body_json(json!({"username": "clips", "password": "pw", "recaptcha": ""})))
        .respond_with(ResponseTemplate::new(200).set_body_string(tok).insert_header("content-type", "text/plain"))
        .expect(times)
        .mount(server)
        .await;
}

fn client(server: &MockServer, base_path: &str) -> FileBrowserClient {
    let lan = BaseUrl::parse(&format!("{}{}", server.uri(), base_path)).unwrap();
    let public = BaseUrl::parse(&format!("https://fb.example.com{base_path}")).unwrap();
    FileBrowserClient::new(lan, public, "clips", "pw").unwrap()
}

#[tokio::test]
async fn reads_version_without_login() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"<html><script>window.FileBrowser = {"BaseURL":"","Version":"2.63.23","NoAuth":false}</script></html>"#,
        ))
        .mount(&server)
        .await;
    assert_eq!(client(&server, "").version().await.unwrap(), "2.63.23");
}

#[tokio::test]
async fn creates_share_with_x_auth_and_documented_body() {
    let server = MockServer::start().await;
    let tok = token(full_perm());
    login_mock(&server, &tok, 1).await;
    Mock::given(method("POST"))
        .and(path("/api/share/Kilppek/OBS%20Clips/clipshare/abc/video.mp4"))
        .and(header("X-Auth", tok.as_str()))
        .and(body_json(json!({"password": "", "expires": "7", "unit": "days"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "hash": "Ab-_12cd", "path": "/Kilppek/OBS Clips/clipshare/abc/video.mp4",
            "userID": 2, "expire": 1767225600, "hasPassword": false
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/share/a.mp4"))
        .and(body_json(json!({"password": "", "expires": "", "unit": "days"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"hash": "Zz", "path": "/a.mp4", "userID": 2, "expire": 0})))
        .expect(1)
        .mount(&server)
        .await;

    let c = client(&server, "");
    let s = c.create_share("/Kilppek/OBS Clips/clipshare/abc/video.mp4", Expiry::Days(7)).await.unwrap();
    assert_eq!(s.hash, "Ab-_12cd");
    assert_eq!(s.expire, 1767225600);
    assert_eq!(c.public_url(&s, "video.mp4"), "https://fb.example.com/api/public/dl/Ab-_12cd/video.mp4?inline=true");

    // Token is reused: login mock expects exactly one call.
    let never = c.create_share("/a.mp4", Expiry::Never).await.unwrap();
    assert_eq!(never.expire, 0);
}

#[tokio::test]
async fn supports_base_path() {
    let server = MockServer::start().await;
    let tok = token(full_perm());
    Mock::given(method("POST"))
        .and(path("/files/api/login"))
        .respond_with(ResponseTemplate::new(200).set_body_string(tok.clone()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/files/api/share/Ab-_12cd"))
        .and(header("X-Auth", tok.as_str()))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    let c = client(&server, "/files");
    c.delete_share("Ab-_12cd").await.unwrap();
    let link = qshare_core::server::ShareLink { hash: "h".into(), path: "/x".into(), expire: 0 };
    assert_eq!(c.public_url(&link, "index.html"), "https://fb.example.com/files/api/public/dl/h/index.html?inline=true");
}

#[tokio::test]
async fn logs_in_again_once_on_401() {
    let server = MockServer::start().await;
    let tok = token(full_perm());
    login_mock(&server, &tok, 2).await;
    Mock::given(method("GET"))
        .and(path("/api/share/a.mp4"))
        .respond_with(ResponseTemplate::new(401))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/share/a.mp4"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"hash": "h1", "path": "/a.mp4", "userID": 2, "expire": 0, "hasPassword": false}
        ])))
        .with_priority(2)
        .mount(&server)
        .await;
    let list = client(&server, "").list_shares("/a.mp4").await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].hash, "h1");
}

#[tokio::test]
async fn second_401_is_a_clear_error() {
    let server = MockServer::start().await;
    login_mock(&server, &token(full_perm()), 2).await;
    Mock::given(method("GET"))
        .and(path("/api/resources/a.mp4"))
        .respond_with(ResponseTemplate::new(401))
        .expect(2)
        .mount(&server)
        .await;
    let err = client(&server, "").stat("/a.mp4").await.unwrap_err();
    assert!(matches!(err, Error::Unauthorized), "{err}");
}

#[tokio::test]
async fn bad_password_is_login_failed() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/login"))
        .respond_with(ResponseTemplate::new(403).set_body_string("403 Forbidden"))
        .mount(&server)
        .await;
    let err = client(&server, "").permissions().await.unwrap_err();
    assert!(matches!(err, Error::LoginFailed(ref u) if u == "clips"), "{err}");
}

#[tokio::test]
async fn reads_permissions_and_reports_missing() {
    let server = MockServer::start().await;
    login_mock(
        &server,
        &token(json!({"admin": false, "create": false, "delete": false, "share": true, "download": false})),
        1,
    )
    .await;
    let p = client(&server, "").permissions().await.unwrap();
    assert!(p.share && !p.download && !p.create);
    assert_eq!(p.missing(false), vec!["download"]);
    assert_eq!(p.missing(true), vec!["download", "create"]);
}

#[tokio::test]
async fn stats_files_and_creates_folders() {
    let server = MockServer::start().await;
    login_mock(&server, &token(full_perm()), 1).await;
    Mock::given(method("GET"))
        .and(path("/api/resources/OBS%20Clips/a%23b.mp4"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "path": "/OBS Clips/a#b.mp4", "name": "a#b.mp4", "size": 169468464, "extension": ".mp4",
            "modified": "2026-11-18T20:41:23Z", "mode": 420, "isDir": false, "isSymlink": false, "type": "video"
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/resources/up/clipshare/abc/"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/share/missing.mp4"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(&server)
        .await;
    let c = client(&server, "");
    let f = c.stat("/OBS Clips/a#b.mp4").await.unwrap();
    assert_eq!(f.size, 169_468_464);
    assert!(!f.is_dir);
    c.mkdir("/up/clipshare/abc").await.unwrap();
    let err = c.list_shares("/missing.mp4").await.unwrap_err();
    assert!(matches!(err, Error::Http { status: 500, .. }), "{err}");
}

#[test]
fn token_payload_decodes() {
    let p = permissions_from_token(&token(full_perm())).unwrap();
    assert!(p.share && p.download && p.create && p.delete && !p.admin);
    assert!(permissions_from_token("not-a-token").is_err());
}
