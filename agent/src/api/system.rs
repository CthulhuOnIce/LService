use super::{bad, stepup, ApiResult};
use crate::auth::Ctx;
use crate::state::Shared;
use axum::{
    extract::{ws::Message, Path, Query, State, WebSocketUpgrade},
    response::Response,
    routing::{get, post},
    Extension, Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};

pub fn public_routes() -> Router<Shared> {
    Router::new().route("/api/health", get(|| async { Json(json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") })) }))
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/system/summary", get(summary))
        .route("/api/caps", get(|| async { Json(crate::platform::caps()) }))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/audit", get(audit))
        .route("/api/events", get(events_ws))
        .route("/api/tailscale", get(ts_status))
        .route("/api/tailscale/serve", post(ts_serve))
        .route("/api/power/{action}", post(power))
        .route("/api/update", get(update_check))
        .route("/api/update/install", post(update_install))
}

async fn summary(State(st): State<Shared>) -> Json<Value> {
    let cfg = st.config.read().clone();
    let m = st.sysmon.quick();
    Json(json!({
        "pc_name": cfg.pc_name,
        "accent": cfg.accent,
        "badge": cfg.badge(),
        "open_desktop_on_launch": cfg.open_desktop_on_launch,
        "hostname": hostname::get().map(|h| h.to_string_lossy().to_string()).unwrap_or_default(),
        "os": m.os,
        "uptime": m.uptime,
        "cpu": m.cpu,
        "mem_used": m.mem_used,
        "mem_total": m.mem_total,
        "user": crate::platform::interactive_user(),
        "agent_uptime": st.started.elapsed().as_secs(),
        "version": env!("CARGO_PKG_VERSION"),
        "viewers": st.desktop.viewer_count(),
        "terminals": st.terminals.count(),
        "caps": crate::platform::caps(),
        "desktop_defaults": cfg.desktop,
    }))
}

async fn get_settings(State(st): State<Shared>) -> Json<Value> {
    let mut v = serde_json::to_value(&*st.config.read()).unwrap();
    v["data_dir"] = json!(st.data.root.display().to_string());
    Json(v)
}

async fn put_settings(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(new): Json<crate::config::Config>) -> ApiResult<Json<Value>> {
    let sensitive_changed = {
        let cur = st.config.read();
        cur.bind != new.bind
            || cur.port != new.port
            || cur.tls.cert != new.tls.cert
            || cur.tls.key != new.tls.key
            || cur.tailscale.identity_headers != new.tailscale.identity_headers
            || cur.tailscale.auto_login != new.tailscale.auto_login
            || cur.updates.repo != new.updates.repo
            || cur.updates.pubkey != new.updates.pubkey
            || serde_json::to_string(&cur.terminal.custom_profiles).ok() != serde_json::to_string(&new.terminal.custom_profiles).ok()
    };
    if sensitive_changed && !ctx.stepped_up() {
        return Err(stepup());
    }
    if new.pc_name.trim().is_empty() {
        return Err(bad("PC name cannot be empty"));
    }
    if !new.accent.starts_with('#') || !(new.accent.len() == 4 || new.accent.len() == 7) {
        return Err(bad("accent must be a #rgb or #rrggbb colour"));
    }
    if !["verify", "trust", "ignore"].contains(&new.tailscale.identity_headers.as_str()) {
        return Err(bad("tailscale.identity_headers must be verify, trust or ignore"));
    }
    let restart_needed = {
        let cur = st.config.read();
        cur.bind != new.bind || cur.port != new.port || cur.tls.cert != new.tls.cert || cur.tls.key != new.tls.key
    };
    *st.config.write() = new;
    st.save_config()?;
    st.db.audit(&ctx.ip, "settings", if sensitive_changed { "security-relevant settings changed" } else { "settings changed" });
    st.events.emit("settings", json!({}));
    Ok(Json(json!({ "ok": true, "restart_needed": restart_needed })))
}

#[derive(Deserialize)]
struct AuditQ {
    before: Option<i64>,
    #[serde(default)]
    q: String,
}

async fn audit(State(st): State<Shared>, Query(q): Query<AuditQ>) -> Json<Value> {
    Json(json!(st.db.audit_list(q.before, 200, &q.q)))
}

async fn events_ws(State(st): State<Shared>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |mut sock| async move {
        let mut rx = st.events.subscribe();
        let _ = sock.send(Message::Text(json!({ "type": "hello", "data": { "version": env!("CARGO_PKG_VERSION") } }).to_string().into())).await;
        let mut ping = tokio::time::interval(std::time::Duration::from_secs(20));
        loop {
            tokio::select! {
                ev = rx.recv() => match ev {
                    Ok(v) => if sock.send(Message::Text(v.to_string().into())).await.is_err() { break },
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                },
                m = sock.recv() => match m {
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                },
                _ = ping.tick() => if sock.send(Message::Ping(Default::default())).await.is_err() { break },
            }
        }
    })
}

async fn ts_status(State(st): State<Shared>) -> Json<Value> {
    Json(st.tailscale.status().await)
}

#[derive(Deserialize)]
struct ServeReq {
    enable: bool,
}

async fn ts_serve(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(r): Json<ServeReq>) -> ApiResult<Json<Value>> {
    if !ctx.stepped_up() {
        return Err(stepup());
    }
    let out = if r.enable { st.tailscale.enable_serve(st.port).await } else { st.tailscale.disable_serve().await };
    st.db.audit(&ctx.ip, "tailscale_serve", if r.enable { "enable" } else { "disable" });
    Ok(Json(json!({ "ok": out.is_ok(), "output": out.unwrap_or_else(|e| e.to_string()) })))
}

async fn power(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Path(action): Path<String>) -> ApiResult<Json<Value>> {
    if matches!(action.as_str(), "restart" | "shutdown" | "logoff") && !ctx.stepped_up() {
        return Err(stepup());
    }
    st.db.audit(&ctx.ip, "power", &action);
    if action == "restart" {
        st.events.emit("restarting", json!({ "by": ctx.ip }));
    }
    crate::platform::power(&action).await.map_err(|e| bad(e.to_string()))?;
    Ok(Json(json!({ "ok": true })))
}

async fn update_check(State(st): State<Shared>) -> ApiResult<Json<Value>> {
    let cfg = st.config.read().updates.clone();
    let info = crate::update::check(&cfg).await.map_err(|e| bad(e.to_string()))?;
    Ok(Json(serde_json::to_value(info)?))
}

async fn update_install(State(st): State<Shared>, Extension(ctx): Extension<Ctx>) -> ApiResult<Json<Value>> {
    if !ctx.stepped_up() {
        return Err(stepup());
    }
    let cfg = st.config.read().updates.clone();
    let info = crate::update::check(&cfg).await.map_err(|e| bad(e.to_string()))?;
    if !info.newer {
        return Err(bad("already up to date"));
    }
    crate::update::install(&cfg, &info).await.map_err(|e| bad(e.to_string()))?;
    st.db.audit(&ctx.ip, "update", &info.latest);
    crate::update::restart_self();
    Ok(Json(json!({ "ok": true, "version": info.latest })))
}
