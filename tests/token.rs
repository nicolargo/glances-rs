//! `POST /api/5/token` and Bearer auth (ARCHITECTURE.md §7.2) — the flow a
//! Glances v5 client (`glances -c`) runs against a password-protected server.

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use glances_rs::config::Config;
use glances_rs::server::build_router;
use glances_rs::state::AppState;
use serde_json::Value;
use std::sync::Arc;
use tower::ServiceExt;

const PROTECTED: &str = "[server]\npassword = \"s3cret\"\ntoken_expire_minutes = 5";

fn app_with(toml: &str) -> (Arc<AppState>, Router) {
    let app = AppState::new(Config::from_toml(toml).unwrap());
    (app.clone(), build_router(app))
}

async fn send(
    router: &Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, body)
}

fn basic(user_pass: &str) -> String {
    format!("Basic {}", BASE64_STANDARD.encode(user_pass))
}

fn post_token(auth: Option<&str>) -> Request<Body> {
    let mut builder = Request::post("/api/5/token");
    if let Some(auth) = auth {
        builder = builder.header(header::AUTHORIZATION, auth);
    }
    builder.body(Body::empty()).unwrap()
}

fn get_with(path: &str, auth: &str) -> Request<Body> {
    Request::get(path)
        .header(header::AUTHORIZATION, auth)
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn token_is_404_when_no_password_is_configured() {
    // The Glances client reads 404 as "this server has no auth: go on".
    let (_, router) = app_with("");
    let (status, _, _) = send(&router, post_token(None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn token_without_or_with_wrong_credentials_is_401() {
    let (_, router) = app_with(PROTECTED);
    let (status, headers, _) = send(&router, post_token(None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(headers.contains_key(header::WWW_AUTHENTICATE));
    let (status, _, _) = send(&router, post_token(Some(&basic("glances:wrong")))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn token_then_bearer_reads_the_api() {
    let (app, router) = app_with(PROTECTED);
    let (status, _, body) = send(&router, post_token(Some(&basic("glances:s3cret")))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["token_type"], "bearer");
    assert_eq!(body["expires_in"], 300);
    let token = body["access_token"].as_str().unwrap().to_owned();
    assert!(!token.is_empty());
    // Minting a token is inert: no collector woke up.
    assert_eq!(app.active_collectors().await, 0);

    let (status, _, _) = send(
        &router,
        get_with("/api/5/all/info", &format!("Bearer {token}")),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = send(&router, get_with("/api/5/mem", &format!("Bearer {token}"))).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn unknown_bearer_is_401_with_bearer_challenge() {
    let (_, router) = app_with(PROTECTED);
    let (status, headers, _) = send(&router, get_with("/api/5/mem", "Bearer forged")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers.get(header::WWW_AUTHENTICATE).unwrap(), "Bearer");
}

#[tokio::test]
async fn a_token_cannot_mint_another_token() {
    let (_, router) = app_with(PROTECTED);
    let (_, _, body) = send(&router, post_token(Some(&basic("glances:s3cret")))).await;
    let token = body["access_token"].as_str().unwrap();
    let (status, _, _) = send(&router, post_token(Some(&format!("Bearer {token}")))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn token_route_is_post_only() {
    let (_, router) = app_with(PROTECTED);
    let (status, _, _) = send(&router, get_with("/api/5/token", &basic("glances:s3cret"))).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
}
