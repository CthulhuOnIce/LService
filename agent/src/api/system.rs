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
        .route("/api/settings/backup", get(backup))
        .route("/api/settings/restore", post(restore))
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
    check_config(&new).map_err(bad)?;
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

fn check_config(c: &crate::config::Config) -> Result<(), &'static str> {
    if c.pc_name.trim().is_empty() {
        return Err("PC name cannot be empty");
    }
    if !c.accent.starts_with('#') || !(c.accent.len() == 4 || c.accent.len() == 7) {
        return Err("accent must be a #rgb or #rrggbb colour");
    }
    if !["verify", "trust", "ignore"].contains(&c.tailscale.identity_headers.as_str()) {
        return Err("tailscale.identity_headers must be verify, trust or ignore");
    }
    Ok(())
}

/// Settings and your apps as one JSON file. Sign-in data (password, passkeys, TOTP, sessions)
/// stays out of it, so a backup can't be used to sign in.
async fn backup(State(st): State<Shared>, Extension(ctx): Extension<Ctx>) -> Response {
    let cfg = st.config.read().clone();
    let body = json!({
        "lservice_backup": 1,
        "version": env!("CARGO_PKG_VERSION"),
        "created": chrono::Utc::now().to_rfc3339(),
        "pc_name": cfg.pc_name,
        "config": cfg,
        "apps": st.actions.export_all(),
    });
    st.db.audit(&ctx.ip, "backup", "settings and apps exported");
    let name: String = cfg.pc_name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let date = chrono::Local::now().format("%Y-%m-%d");
    axum::response::IntoResponse::into_response((
        [
            (axum::http::header::CONTENT_TYPE, "application/json".to_string()),
            (axum::http::header::CONTENT_DISPOSITION, format!("attachment; filename=\"lservice-{name}-{date}.json\"")),
        ],
        serde_json::to_string_pretty(&body).unwrap_or_default(),
    ))
}

#[derive(Deserialize)]
struct RestoreBody {
    lservice_backup: u32,
    #[serde(default)]
    config: Option<crate::config::Config>,
    #[serde(default)]
    apps: std::collections::BTreeMap<String, String>,
    /// Restore the network settings too (bind address, port, TLS). Off by default, because a
    /// backup from another PC could make this one unreachable.
    #[serde(default)]
    network: bool,
}

/// Restores settings and apps from a backup. Apps with the same id are replaced; others stay.
async fn restore(State(st): State<Shared>, Extension(ctx): Extension<Ctx>, Json(b): Json<RestoreBody>) -> ApiResult<Json<Value>> {
    if !ctx.stepped_up() {
        return Err(stepup());
    }
    if b.lservice_backup != 1 {
        return Err(bad("this backup was made by a newer LService"));
    }
    // validate everything before changing anything
    let mut apps = Vec::new();
    for (id, yaml) in &b.apps {
        apps.push((crate::actions::Actions::check_import(id, yaml).map_err(bad)?, yaml));
    }
    let mut restart_needed = false;
    if let Some(mut c) = b.config {
        check_config(&c).map_err(bad)?;
        let cur = st.config.read().clone();
        if b.network {
            restart_needed = cur.bind != c.bind || cur.port != c.port || cur.tls.cert != c.tls.cert || cur.tls.key != c.tls.key;
        } else {
            c.bind = cur.bind;
            c.port = cur.port;
            c.tls = cur.tls;
        }
        *st.config.write() = c;
        st.save_config()?;
    }
    for (d, yaml) in &apps {
        st.actions.save(d, Some(yaml))?;
    }
    st.db.audit(&ctx.ip, "restore", &format!("settings restored, {} apps", apps.len()));
    st.events.emit("settings", json!({}));
    st.events.emit("apps", json!({}));
    Ok(Json(json!({ "ok": true, "apps": apps.len(), "restart_needed": restart_needed })))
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
