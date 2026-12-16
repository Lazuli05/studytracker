use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::Local;
use serde::Deserialize;
use tokio::sync::watch;

use crate::models::{AppSettings, NewRuleRequest, PomodoroActionRequest};
use crate::tracker::SharedState;

const INDEX_HTML: &str = include_str!("../web/index.html");

pub struct ServerApp {
    pub shared: Arc<SharedState>,
    pub shutdown_tx: watch::Sender<bool>,
}

pub fn build_router(app: Arc<ServerApp>) -> Router {
    Router::new()
        .route("/", get(serve_index))
        .route("/ws", get(ws_upgrade))
        .route("/api/health", get(api_health))
        .route("/api/live", get(api_live))
        .route("/api/preview", get(api_preview))
        .route("/api/day", get(api_day))
        .route("/api/week", get(api_week))
        .route("/api/pause", post(api_toggle_pause))
        .route("/api/pomodoro", post(api_pomodoro))
        .route("/api/scan-now", post(api_scan_now))
        .route("/api/settings", get(api_get_settings).post(api_save_settings))
        .route("/api/rules", get(api_list_rules).post(api_add_rule))
        .route("/api/rules/{id}", delete(api_delete_rule))
        .route("/api/export", get(api_export))
        .route("/api/tab-closing", post(api_tab_closing))
        .route("/api/shutdown", post(api_shutdown_now))
        .with_state(app)
}

async fn serve_index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn api_health(State(app): State<Arc<ServerApp>>) -> impl IntoResponse {
    Json(serde_json::json!({
        "status": "ok",
        "active_clients": app.shared.active_clients.load(Ordering::Relaxed),
        "port": app.shared.server_port,
    }))
}

async fn api_live(State(app): State<Arc<ServerApp>>) -> impl IntoResponse {
    let snap = app.shared.latest_snapshot.lock().ok().and_then(|g| g.clone());
    match snap {
        Some(s) => Json(serde_json::to_value(s).unwrap_or_default()).into_response(),
        None => (StatusCode::ACCEPTED, Json(serde_json::json!({"initializing": true}))).into_response(),
    }
}

async fn api_preview(State(app): State<Arc<ServerApp>>) -> Response {
    let bytes = app
        .shared
        .last_preview_bmp
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|(_, b)| b.clone()));
    match bytes {
        Some(b) if !b.is_empty() => (
            [
                (header::CONTENT_TYPE, "image/bmp"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            b,
        )
            .into_response(),
        _ => StatusCode::NO_CONTENT.into_response(),
    }
}

#[derive(Deserialize)]
struct DateQuery {
    date: Option<String>,
}

async fn api_day(
    State(app): State<Arc<ServerApp>>,
    Query(q): Query<DateQuery>,
) -> impl IntoResponse {
    let date = q
        .date
        .unwrap_or_else(|| Local::now().format("%Y-%m-%d").to_string());
    let settings = app.shared.settings.lock().map(|s| s.clone()).unwrap_or_default();
    let summary = app
        .shared
        .storage
        .lock()
        .map(|st| st.get_day_summary(&date, &settings))
        .ok();
    match summary {
        Some(s) => Json(s).into_response(),
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[derive(Deserialize)]
struct WeekQuery {
    end: Option<String>,
}

async fn api_week(
    State(app): State<Arc<ServerApp>>,
    Query(q): Query<WeekQuery>,
) -> impl IntoResponse {
    let end = q
        .end
        .unwrap_or_else(|| Local::now().format("%Y-%m-%d").to_string());
    let summary = app
        .shared
        .storage
        .lock()
        .map(|st| st.get_week_summary(&end))
        .ok();
    match summary {
        Some(s) => Json(s).into_response(),
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[derive(Deserialize)]
struct PauseBody {
    paused: Option<bool>,
}

async fn api_toggle_pause(
    State(app): State<Arc<ServerApp>>,
    body: Option<Json<PauseBody>>,
) -> impl IntoResponse {
    let next = match body.and_then(|b| b.0.paused) {
        Some(v) => {
            app.shared.paused.store(v, Ordering::Relaxed);
            v
        }
        None => !app.shared.paused.fetch_xor(true, Ordering::Relaxed),
    };
    app.shared.force_scan.store(true, Ordering::Relaxed);
    Json(serde_json::json!({ "paused": next }))
}

async fn api_scan_now(State(app): State<Arc<ServerApp>>) -> impl IntoResponse {
    app.shared.force_scan.store(true, Ordering::Relaxed);
    Json(serde_json::json!({ "ok": true }))
}

async fn api_pomodoro(
    State(app): State<Arc<ServerApp>>,
    Json(req): Json<PomodoroActionRequest>,
) -> impl IntoResponse {
    if req.action == "lock_in" {
        app.shared.paused.store(false, Ordering::Relaxed);
    }
    let snap = app
        .shared
        .pomodoro
        .lock()
        .map(|mut p| p.apply_action(req))
        .ok();
    app.shared.force_scan.store(true, Ordering::Relaxed);
    match snap {
        Some(s) => Json(s).into_response(),
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn api_get_settings(State(app): State<Arc<ServerApp>>) -> impl IntoResponse {
    let s = app.shared.settings.lock().map(|g| g.clone()).unwrap_or_default();
    Json(s)
}

async fn api_save_settings(
    State(app): State<Arc<ServerApp>>,
    Json(mut incoming): Json<AppSettings>,
) -> impl IntoResponse {
    incoming.daily_goal_minutes = incoming.daily_goal_minutes.clamp(15, 960);
    incoming.idle_timeout_secs = incoming.idle_timeout_secs.clamp(30, 3600);
    incoming.sample_interval_secs = incoming.sample_interval_secs.clamp(2, 10);
    incoming.shutdown_grace_secs = incoming.shutdown_grace_secs.clamp(3, 30);

    if let Ok(st) = app.shared.storage.lock() {
        let _ = st.save_settings(&incoming);
    }
    if let Ok(mut cur) = app.shared.settings.lock() {
        *cur = incoming.clone();
    }
    app.shared.force_scan.store(true, Ordering::Relaxed);
    Json(incoming)
}

async fn api_list_rules(State(app): State<Arc<ServerApp>>) -> impl IntoResponse {
    let rules = app.shared.rules.lock().map(|g| g.clone()).unwrap_or_default();
    Json(rules)
}

async fn api_add_rule(
    State(app): State<Arc<ServerApp>>,
    Json(req): Json<NewRuleRequest>,
) -> impl IntoResponse {
    if req.pattern.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "empty pattern"})),
        )
            .into_response();
    }
    let res = app.shared.storage.lock().ok().and_then(|st| {
        let rule = st.upsert_rule(&req).ok()?;
        let updated_blocks = st.apply_rule_retroactively(&rule).unwrap_or(0);
        Some((rule, updated_blocks))
    });
    app.shared.reload_rules();
    match res {
        Some((rule, updated_blocks)) => Json(serde_json::json!({
            "rule": rule,
            "updated_blocks": updated_blocks,
        }))
        .into_response(),
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn api_delete_rule(
    State(app): State<Arc<ServerApp>>,
    Path(id): Path<i64>,
) -> impl IntoResponse {
    if let Ok(st) = app.shared.storage.lock() {
        let _ = st.delete_rule(id);
    }
    app.shared.reload_rules();
    Json(serde_json::json!({ "deleted": id }))
}

async fn api_export(
    State(app): State<Arc<ServerApp>>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let date = q
        .get("date")
        .cloned()
        .unwrap_or_else(|| Local::now().format("%Y-%m-%d").to_string());
    let fmt = q.get("format").map(|s| s.as_str()).unwrap_or("csv");

    if fmt == "json" {
        let settings = app.shared.settings.lock().map(|s| s.clone()).unwrap_or_default();
        let data = app
            .shared
            .storage
            .lock()
            .map(|st| st.get_day_summary(&date, &settings))
            .ok();
        let body = serde_json::to_string_pretty(&data).unwrap_or_else(|_| "{}".into());
        (
            [
                (header::CONTENT_TYPE, "application/json; charset=utf-8".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"studypulse-{}.json\"", date),
                ),
            ],
            body,
        )
            .into_response()
    } else {
        let csv = app
            .shared
            .storage
            .lock()
            .map(|st| st.export_day_csv(&date))
            .unwrap_or_default();
        (
            [
                (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
                (
                    header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"studypulse-{}.csv\"", date),
                ),
            ],
            csv,
        )
            .into_response()
    }
}

async fn api_tab_closing(State(_app): State<Arc<ServerApp>>) -> StatusCode {
    // WebSocket ClientGuard automatically triggers the 5s timer when active_clients reaches 0.
    StatusCode::NO_CONTENT
}

async fn api_shutdown_now(State(app): State<Arc<ServerApp>>) -> impl IntoResponse {
    app.shared.shutdown_flag.store(true, Ordering::Relaxed);
    let _ = app.shutdown_tx.send(true);
    Json(serde_json::json!({ "shutting_down": true }))
}

struct ClientGuard {
    shared: Arc<SharedState>,
}

impl ClientGuard {
    fn acquire(shared: Arc<SharedState>) -> Self {
        shared.active_clients.fetch_add(1, Ordering::SeqCst);
        shared.ever_connected.store(true, Ordering::SeqCst);
        if let Ok(mut z) = shared.last_zero_at.lock() {
            *z = None;
        }
        Self { shared }
    }
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        let prev = self.shared.active_clients.fetch_sub(1, Ordering::SeqCst);
        if prev <= 1 {
            if let Ok(mut z) = self.shared.last_zero_at.lock() {
                *z = Some(Instant::now());
            }
        }
    }
}

async fn ws_upgrade(
    ws: WebSocketUpgrade,
    State(app): State<Arc<ServerApp>>,
) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_ws(socket, app))
}

async fn handle_ws(mut socket: WebSocket, app: Arc<ServerApp>) {
    let _guard = ClientGuard::acquire(app.shared.clone());

    // Immediately push latest snapshot if available
    if let Some(snap) = app.shared.latest_snapshot.lock().ok().and_then(|g| g.clone()) {
        if let Ok(txt) = serde_json::to_string(&snap) {
            if socket.send(Message::Text(txt.into())).await.is_err() {
                return;
            }
        }
    }

    let mut rx = app.shared.live_tx.subscribe();
    let mut ping_interval = tokio::time::interval(Duration::from_millis(1500));
    ping_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_pong = Instant::now();
    let mut last_tick = Instant::now();

    loop {
        tokio::select! {
            _ = ping_interval.tick() => {
                let now = Instant::now();
                // If the PC just woke from sleep / lid-closed Modern Standby, the tick gap
                // will be >> 1.5s — reset pong deadline so we don't drop a live tab on wake!
                if now.duration_since(last_tick) > Duration::from_secs(5) {
                    last_pong = now;
                }
                last_tick = now;

                if app.shared.shutdown_flag.load(Ordering::Relaxed) {
                    let _ = socket.send(Message::Close(None)).await;
                    break;
                }
                // Detect silently severed connections within ~4.5s
                if last_pong.elapsed() > Duration::from_millis(4500) {
                    break;
                }
                if socket.send(Message::Ping(vec![1].into())).await.is_err() {
                    break;
                }
            }
            live = rx.recv() => {
                match live {
                    Ok(snap) => {
                        if let Ok(txt) = serde_json::to_string(&snap) {
                            if socket.send(Message::Text(txt.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Pong(_))) => {
                        last_pong = Instant::now();
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        last_pong = Instant::now();
                        let _ = socket.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(Message::Text(_))) => {
                        last_pong = Instant::now();
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => {
                        break;
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Spawns the 5-second tab-close watchdog.
/// Once at least one tab has connected, if all tabs stay closed for > grace_secs (default 5s),
/// signals graceful server & tracker shutdown.
pub fn spawn_tab_watchdog(app: Arc<ServerApp>) {
    let started_at = Instant::now();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(200));
        let mut last_tick = Instant::now();
        let mut wake_grace_until: Option<Instant> = None;

        loop {
            tick.tick().await;
            let now = Instant::now();

            // Detect OS sleep/lid-close wake jump (> 3s between 200ms ticks):
            // grant a 15s grace window so the browser tab can wake & reconnect its WebSocket!
            if now.duration_since(last_tick) > Duration::from_secs(3) {
                wake_grace_until = Some(now + Duration::from_secs(15));
                if let Ok(mut z) = app.shared.last_zero_at.lock() {
                    if z.is_some() {
                        *z = Some(now);
                    }
                }
            }
            last_tick = now;

            if app.shared.shutdown_flag.load(Ordering::Relaxed) {
                let _ = app.shutdown_tx.send(true);
                break;
            }
            if app.shared.no_auto_shutdown {
                continue;
            }
            if wake_grace_until.map(|u| now < u).unwrap_or(false) {
                continue;
            }

            let active = app.shared.active_clients.load(Ordering::SeqCst);
            let ever = app.shared.ever_connected.load(Ordering::SeqCst);

            if !ever {
                // Startup grace period (25s) in case the browser takes a moment to open
                if started_at.elapsed() >= Duration::from_secs(25) {
                    eprintln!("[StudyPulse] No browser tab connected within 25s — exiting cleanly.");
                    app.shared.shutdown_flag.store(true, Ordering::Relaxed);
                    let _ = app.shutdown_tx.send(true);
                    break;
                }
                continue;
            }

            if active == 0 {
                let grace_secs = app
                    .shared
                    .settings
                    .lock()
                    .map(|s| s.shutdown_grace_secs)
                    .unwrap_or(5);
                let disconnected_for = app
                    .shared
                    .last_zero_at
                    .lock()
                    .ok()
                    .and_then(|g| *g)
                    .map(|t| t.elapsed());

                if let Some(elapsed) = disconnected_for {
                    if elapsed >= Duration::from_secs(grace_secs) {
                        eprintln!(
                            "[StudyPulse] Dashboard tab closed for {:.1}s (>{}s) — shutting down backend.",
                            elapsed.as_secs_f32(),
                            grace_secs
                        );
                        app.shared.shutdown_flag.store(true, Ordering::Relaxed);
                        let _ = app.shutdown_tx.send(true);
                        break;
                    }
                }
            }
        }
    });
}
