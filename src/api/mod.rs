//! REST API route handlers (ARCHITECTURE.md §6). Status-code grid (§6.2):
//! `200` always carries real data, `404` unknown/unavailable plugin,
//! `503` collection did not start within the guard timeout.

pub mod security;

use crate::alerts::effective_global;
use crate::collector::{EnsureError, ensure_plugin};
use crate::config::Thresholds;
use crate::plugins::PluginId;
use crate::plugins::fields::{FieldInfo, alert_fields, fields};
use crate::state::AppState;
use axum::extract::Request;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bytes::Bytes;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use tokio::task::JoinSet;

/// The `/api/5` sub-router, wrapped in the §7 security layers (auth, CORS,
/// trusted host). The probes are merged separately at the top level, so
/// they are never covered by these layers (§6.4).
pub fn api_router(app: Arc<AppState>) -> Router {
    let routes = Router::new()
        .route("/api/5/token", post(issue_token))
        .route("/api/5/pluginslist", get(plugins_list))
        .route("/api/5/all", get(all_stats))
        .route("/api/5/alert", get(alert_history))
        .route("/api/5/alert/incidents", get(alert_incidents))
        .route("/api/5/all/info", get(all_info))
        .route("/api/5/all/limits", get(all_limits))
        .route("/api/5/{plugin}/info", get(plugin_info))
        .route("/api/5/{plugin}/limits", get(plugin_limits))
        .route("/api/5/{plugin}", get(plugin_stats))
        .with_state(app.clone());
    security::apply_security(routes, app)
}

/// `POST /api/5/token` — trade the password for a Bearer token (§7.2), the
/// first call of a Glances v5 client (`glances -c`) when a password is set.
///
/// - No password configured ⇒ `404`: there is nothing to authenticate, and
///   the Glances client reads a `404` as "go on without a token".
/// - The auth layer has already checked the credentials; this route also
///   insists they were **Basic**, so a token cannot mint its own successor
///   (the client asks again with the password when its token expires).
/// - Inert: never wakes or waits on a collector.
async fn issue_token(State(app): State<Arc<AppState>>, request: Request) -> Response {
    if app.config.server.password.is_none() {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "detail": "token auth not configured" })),
        )
            .into_response();
    }
    if security::bearer_token(&request).is_some() {
        return security::unauthorized();
    }
    match app.tokens.issue() {
        Some(token) => Json(json!({
            "access_token": token,
            "token_type": "bearer",
            "expires_in": app.tokens.ttl_secs(),
        }))
        .into_response(),
        None => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "detail": "random source unavailable" })),
        )
            .into_response(),
    }
}

/// `GET /api/5/pluginslist` — sorted names of the plugins this server
/// exposes (implemented and enabled). Cheap: names only, no wake-up.
async fn plugins_list(State(app): State<Arc<AppState>>) -> Json<Vec<&'static str>> {
    let mut names: Vec<&'static str> = PluginId::ALL
        .into_iter()
        .filter(|id| app.is_registered(*id))
        .map(PluginId::as_str)
        .collect();
    names.sort_unstable();
    Json(names)
}

/// `GET /api/5/all` — every registered plugin at once, as an object keyed
/// by plugin name (matching Glances' `store.as_dict()`).
///
/// Plugins are woken **concurrently** (§5.2): the latency is the slowest
/// plugin's warm-up, not the sum. **Partial-failure policy** (§6.3): a
/// plugin that errs (timeout or not-registered) is simply absent from the
/// object and the response is still `200` — an aggregate route must not
/// collapse for one slow component.
async fn all_stats(State(app): State<Arc<AppState>>) -> Response {
    let mut set = JoinSet::new();
    for id in PluginId::ALL {
        if !app.is_registered(id) {
            continue;
        }
        let app = app.clone();
        set.spawn(async move { (id, ensure_plugin(&app, id).await) });
    }

    let mut parts: Vec<(&'static str, Bytes)> = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok((id, Ok(body))) = joined {
            parts.push((id.as_str(), body));
        }
    }
    // Keys must come out sorted, matching the previous BTreeMap-backed
    // serde_json::Map key order (no preserve_order feature).
    parts.sort_by_key(|(name, _)| *name);

    // Each `body` is already a serialized JSON object; compose the
    // aggregate without re-parsing or re-serializing any plugin.
    let mut out = Vec::with_capacity(
        2 + parts
            .iter()
            .map(|(n, b)| n.len() + b.len() + 4)
            .sum::<usize>(),
    );
    out.push(b'{');
    for (i, (name, body)) in parts.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        out.push(b'"');
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(b"\":");
        out.extend_from_slice(body);
    }
    out.push(b'}');
    (
        [(header::CONTENT_TYPE, "application/json")],
        Bytes::from(out),
    )
        .into_response()
}

/// `GET /api/5/alert` — the alert event journal (spec §4.4). Read-only: it
/// never wakes or waits on a collector (like `pluginslist`), and returns `200`
/// with a JSON array, `[]` when empty.
async fn alert_history(State(app): State<Arc<AppState>>) -> Json<Vec<Value>> {
    Json(app.alerts.history())
}

/// `GET /api/5/alert/incidents` — the journal collapsed into incidents (one
/// per alert episode, escalations folded in) as `{is_initializing,
/// incidents}`. Read-only like `/alert`: never wakes or waits on a collector,
/// never `503`.
async fn alert_incidents(State(app): State<Arc<AppState>>) -> Json<Value> {
    Json(app.alerts.incidents())
}

/// `GET /api/5/{plugin}` — single dynamic route for every plugin (§6.1).
async fn plugin_stats(State(app): State<Arc<AppState>>, Path(name): Path<String>) -> Response {
    let Some(id) = PluginId::parse(&name).filter(|id| app.is_registered(*id)) else {
        return not_found(&name);
    };
    match ensure_plugin(&app, id).await {
        Ok(body) => ([(header::CONTENT_TYPE, "application/json")], body).into_response(),
        Err(EnsureError::NotRegistered) => not_found(&name),
        Err(EnsureError::Timeout) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "detail":
                    format!("plugin '{name}': collection did not start within the guard timeout")
            })),
        )
            .into_response(),
    }
}

/// `GET /api/5/{plugin}/info` — the static field schema (design spec
/// 2026-08-02). Inert like `pluginslist`/`alert`: no wake, no store, no
/// `503`. `default_thresholds` reflects the operator's configured global
/// thresholds (config-only; no built-in defaults ship).
async fn plugin_info(State(app): State<Arc<AppState>>, Path(name): Path<String>) -> Response {
    let Some(id) = PluginId::parse(&name).filter(|id| app.is_registered(*id)) else {
        return not_found(&name);
    };
    let mut out = Map::new();
    for fi in fields(id) {
        out.insert(fi.field.to_owned(), field_schema(&app, id, fi));
    }
    Json(Value::Object(out)).into_response()
}

/// `GET /api/5/all/info` — every registered plugin's field schema at once,
/// keyed by plugin name (the `/all` analogue of `/{plugin}/info`). Inert:
/// static metadata + config only, never wakes a collector.
async fn all_info(State(app): State<Arc<AppState>>) -> Json<Value> {
    let mut out = Map::new();
    for id in PluginId::ALL {
        if !app.is_registered(id) {
            continue;
        }
        let mut fields_obj = Map::new();
        for fi in fields(id) {
            fields_obj.insert(fi.field.to_owned(), field_schema(&app, id, fi));
        }
        out.insert(id.as_str().to_owned(), Value::Object(fields_obj));
    }
    Json(Value::Object(out))
}

fn field_schema(app: &AppState, id: PluginId, fi: &FieldInfo) -> Value {
    let mut m = Map::new();
    m.insert("description".into(), json!(fi.description));
    m.insert("unit".into(), json!(fi.unit.as_str()));
    if let Some(s) = fi.short_name {
        m.insert("short_name".into(), json!(s));
    }
    if fi.primary_key {
        m.insert("primary_key".into(), json!(true));
    }
    if fi.rate {
        m.insert("rate".into(), json!(true));
    }
    if fi.internal {
        m.insert("internal".into(), json!(true));
    }
    if fi.watched {
        m.insert("watched".into(), json!(true));
        m.insert("watch_direction".into(), json!(fi.direction.as_str()));
        m.insert("prominent".into(), json!(fi.prominent));
        if let Some(dt) = configured_thresholds(app, id, fi.field) {
            m.insert("default_thresholds".into(), dt);
        }
    }
    if let Some(nb) = fi.normalize_by {
        m.insert("normalize_by".into(), json!(nb));
    }
    Value::Object(m)
}

/// The global thresholds in force for `field` (`Some` limits only): the
/// operator's configured block, else the built-in defaults when
/// `[alerts] use_builtin_defaults` is on; `None` otherwise. Per-item overrides
/// are not reflected — `/info` is a per-field schema.
fn configured_thresholds(app: &AppState, id: PluginId, field: &str) -> Option<Value> {
    thresholds_json(&effective_global(&app.config, id, field)?)
}

/// `{careful?, warning?, critical?}` with only the limits set, or `None` when
/// none is.
fn thresholds_json(t: &Thresholds) -> Option<Value> {
    let mut m = Map::new();
    if let Some(c) = t.careful {
        m.insert("careful".into(), json!(c));
    }
    if let Some(w) = t.warning {
        m.insert("warning".into(), json!(w));
    }
    if let Some(cr) = t.critical {
        m.insert("critical".into(), json!(cr));
    }
    (!m.is_empty()).then_some(Value::Object(m))
}

/// `GET /api/5/{plugin}/limits` — the thresholds in force for the plugin's
/// watched fields, keyed by field (`{ "percent": {careful?, warning?,
/// critical?} }`); `{}` when none applies. Per-item overrides, if any, sit
/// under `_per_item` as `{ item: { field: {…} } }`, omitted when empty.
/// Inert like `/info`: static + config only, never wakes a collector, never
/// `503`.
async fn plugin_limits(State(app): State<Arc<AppState>>, Path(name): Path<String>) -> Response {
    let Some(id) = PluginId::parse(&name).filter(|id| app.is_registered(*id)) else {
        return not_found(&name);
    };
    Json(Value::Object(limits_for(&app, id))).into_response()
}

/// `GET /api/5/all/limits` — `{ plugin: limits }` for every registered plugin
/// that has at least one limit in force (the `/all` analogue of
/// `/{plugin}/limits`; plugins with none are left out, as Glances does).
async fn all_limits(State(app): State<Arc<AppState>>) -> Json<Value> {
    let mut out = Map::new();
    for id in PluginId::ALL {
        if !app.is_registered(id) {
            continue;
        }
        let limits = limits_for(&app, id);
        if !limits.is_empty() {
            out.insert(id.as_str().to_owned(), Value::Object(limits));
        }
    }
    Json(Value::Object(out))
}

/// The limits in force for `id`: global per field (configured, else the
/// opt-in built-ins), plus `_per_item` overrides. Only watched fields count —
/// a threshold on any other field never drives `_levels`.
fn limits_for(app: &AppState, id: PluginId) -> Map<String, Value> {
    let mut out = Map::new();
    for fi in alert_fields(id) {
        if let Some(t) = configured_thresholds(app, id, fi.field) {
            out.insert(fi.field.to_owned(), t);
        }
    }
    let mut per_item = Map::new();
    if let Some(pc) = app.config.plugins.get(id.as_str()) {
        for (item, by_field) in &pc.thresholds_by_item {
            let mut fields_obj = Map::new();
            for fi in alert_fields(id) {
                if let Some(t) = by_field.get(fi.field).and_then(thresholds_json) {
                    fields_obj.insert(fi.field.to_owned(), t);
                }
            }
            if !fields_obj.is_empty() {
                per_item.insert(item.clone(), Value::Object(fields_obj));
            }
        }
    }
    if !per_item.is_empty() {
        out.insert("_per_item".into(), Value::Object(per_item));
    }
    out
}

fn not_found(name: &str) -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "detail": format!("unknown plugin '{name}'") })),
    )
        .into_response()
}
