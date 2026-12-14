//! Single-owner authentication.
//!
//! - First run: a one-time claim code (printed to the log and written to `claim-code.txt`)
//!   binds the instance to its owner. The owner sets a password and, when the claim arrives over
//!   Tailscale, their tailnet login is remembered.
//! - Login: automatic for the owner's Tailscale identity, otherwise passkey or password (+TOTP).
//! - Step-up: dangerous actions require a fresh passkey/password check (valid for 5 minutes).
//! - CSRF: cookies are SameSite=Strict and every state-changing request and WebSocket upgrade
//!   must carry an Origin matching the Host.
pub mod webauthn;

use crate::db::now;
use crate::state::Shared;
use argon2::{password_hash::SaltString, Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use axum::{
    extract::{ConnectInfo, Path, Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use parking_lot::Mutex;
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

pub const COOKIE: &str = "ls_session";
const SESSION_MAX_IDLE: i64 = 30 * 24 * 3600;
const STEPUP_SECS: i64 = 5 * 60;

#[derive(Default)]
pub struct AuthState {
    challenges: Mutex<HashMap<String, (Instant, String)>>,
    failures: Mutex<HashMap<String, (Instant, u32)>>,
    pending_totp: Mutex<Option<String>>,
}

/// Request context placed in extensions by the auth middleware.
#[derive(Clone, Debug)]
pub struct Ctx {
    pub token_hash: String,
    pub ip: String,
    pub stepup_until: i64,
}

impl Ctx {
    pub fn stepped_up(&self) -> bool {
        self.stepup_until > now()
    }
}

pub fn random_token(n: usize) -> String {
    let mut b = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut b);
    B64.encode(b)
}

pub fn hash_token(t: &str) -> String {
    hex(&Sha256::digest(t.as_bytes()))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn hash_password(pw: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut rand::thread_rng());
    Ok(Argon2::default().hash_password(pw.as_bytes(), &salt).map_err(|e| anyhow::anyhow!("{e}"))?.to_string())
}

pub fn verify_password(pw: &str, hash: &str) -> bool {
    PasswordHash::new(hash).map(|h| Argon2::default().verify_password(pw.as_bytes(), &h).is_ok()).unwrap_or(false)
}

/// Generate (or return) the claim code for an unclaimed instance.
pub fn ensure_claim_code(st: &Shared) -> Option<String> {
    if st.db.get("claimed").is_some() {
        let _ = std::fs::remove_file(st.data.claim_code());
        return None;
    }
    let code = st.db.get("claim_code").unwrap_or_else(|| {
        // 12 characters from an unambiguous alphabet, shown as XXXX-XXXX-XXXX
        const A: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let mut b = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut b);
        let s: String = b.iter().map(|x| A[(*x as usize) % A.len()] as char).collect();
        let code = format!("{}-{}-{}", &s[..4], &s[4..8], &s[8..]);
        st.db.set("claim_code", &code);
        code
    });
    let _ = std::fs::write(st.data.claim_code(), format!("{code}\n"));
    Some(code)
}

pub fn reset_owner(st: &Shared) {
    for k in ["claimed", "claim_code", "password_hash", "totp_secret", "owner_login"] {
        st.db.del(k);
    }
    st.db.passkeys_clear();
    st.db.sessions_clear();
}

/// The URL origin the browser is using, from Host (and X-Forwarded-Proto on loopback).
pub fn request_origin(headers: &HeaderMap, peer: &SocketAddr, tls: bool) -> (String, String) {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("localhost").to_string();
    let fwd_https = peer.ip().is_loopback()
        && headers.get("x-forwarded-proto").and_then(|h| h.to_str().ok()).map(|p| p.eq_ignore_ascii_case("https")).unwrap_or(false);
    let scheme = if tls || fwd_https || host.ends_with(".ts.net") { "https" } else { "http" };
    let rp_id = host_without_port(&host);
    (format!("{scheme}://{host}"), rp_id)
}

fn host_without_port(host: &str) -> String {
    if host.starts_with('[') {
        return host.split(']').next().unwrap_or(host).trim_start_matches('[').to_string();
    }
    host.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map(|(h, _)| h.to_string()).unwrap_or_else(|| host.to_string())
}

fn cookie_value(headers: &HeaderMap) -> Option<String> {
    for v in headers.get_all(header::COOKIE) {
        let s = v.to_str().ok()?;
        for part in s.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                if k == COOKIE {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

fn set_cookie(token: &str, origin: &str, max_age: i64) -> HeaderValue {
    let secure = if origin.starts_with("https://") || origin.contains("://localhost") || origin.contains("://127.0.0.1") {
        "; Secure"
    } else {
        ""
    };
    HeaderValue::from_str(&format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}")).unwrap()
}

/// Origin header must match the Host for anything that changes state or upgrades to WS.
fn origin_ok(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) else {
        return false;
    };
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    origin.split_once("://").map(|(_, h)| h.trim_end_matches('/') == host).unwrap_or(false)
}

fn is_ws(headers: &HeaderMap) -> bool {
    headers.get(header::UPGRADE).and_then(|v| v.to_str().ok()).map(|v| v.eq_ignore_ascii_case("websocket")).unwrap_or(false)
}

pub fn client_ip(headers: &HeaderMap, peer: &SocketAddr) -> String {
    if peer.ip().is_loopback() {
        if let Some(f) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            return f.split(',').next().unwrap_or("").trim().to_string();
        }
    }
    peer.ip().to_string()
}

pub fn deny(code: StatusCode, msg: &str) -> Response {
    (code, Json(json!({ "error": msg }))).into_response()
}

/// Middleware for everything under /api except the public auth endpoints.
pub async fn require(State(st): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, mut req: Request, next: Next) -> Response {
    let headers = req.headers().clone();
    let state_changing = !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) || is_ws(&headers);
    if state_changing && !origin_ok(&headers) {
        return deny(StatusCode::FORBIDDEN, "bad origin");
    }
    let ip = client_ip(&headers, &peer);
    if let Some(tok) = cookie_value(&headers) {
        let th = hash_token(&tok);
        if let Some((_, last, stepup)) = st.db.session_get(&th) {
            if now() - last < SESSION_MAX_IDLE {
                if now() - last > 60 {
                    st.db.session_touch(&th);
                }
                req.extensions_mut().insert(Ctx { token_hash: th, ip, stepup_until: stepup });
                return next.run(req).await;
            }
            st.db.session_delete(&th);
        }
    }
    // Tailscale auto-login for the owner.
    if let Some(tok) = tailscale_login(&st, &headers, peer).await {
        let th = hash_token(&tok);
        req.extensions_mut().insert(Ctx { token_hash: th, ip, stepup_until: 0 });
        let (origin, _) = request_origin(&headers, &peer, st.tls);
        let mut resp = next.run(req).await;
        resp.headers_mut().append(header::SET_COOKIE, set_cookie(&tok, &origin, SESSION_MAX_IDLE));
        return resp;
    }
    deny(StatusCode::UNAUTHORIZED, "not logged in")
}

async fn tailscale_identity(st: &Shared, headers: &HeaderMap, peer: SocketAddr) -> Option<String> {
    let mode = st.config.read().tailscale.identity_headers.clone();
    st.tailscale.identity(&mode, headers, peer, st.port).await
}

/// Create a session if the request comes from the owner's tailnet identity.
async fn tailscale_login(st: &Shared, headers: &HeaderMap, peer: SocketAddr) -> Option<String> {
    if !st.config.read().tailscale.auto_login {
        return None;
    }
    let owner = st.db.get("owner_login")?;
    let who = tailscale_identity(st, headers, peer).await?;
    if !who.eq_ignore_ascii_case(&owner) {
        return None;
    }
    let tok = random_token(32);
    let ua = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("");
    st.db.session_create(&hash_token(&tok), ua, &client_ip(headers, &peer), "tailscale");
    st.db.audit(&client_ip(headers, &peer), "login", &format!("tailscale identity {who}"));
    Some(tok)
}

fn rate_limited(st: &Shared, ip: &str) -> bool {
    let mut f = st.auth.failures.lock();
    f.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(15 * 60));
    f.get(ip).map(|(_, n)| *n >= 8).unwrap_or(false)
}
fn record_failure(st: &Shared, ip: &str) {
    let mut f = st.auth.failures.lock();
    let e = f.entry(ip.to_string()).or_insert((Instant::now(), 0));
    e.1 += 1;
}

fn new_challenge(st: &Shared) -> (String, String) {
    let id = random_token(12);
    let chal = random_token(32);
    let mut c = st.auth.challenges.lock();
    c.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(300));
    c.insert(id.clone(), (Instant::now(), chal.clone()));
    (id, chal)
}
fn take_challenge(st: &Shared, id: &str) -> Option<String> {
    st.auth.challenges.lock().remove(id).filter(|(t, _)| t.elapsed() < Duration::from_secs(300)).map(|(_, c)| c)
}

fn start_session(st: &Shared, headers: &HeaderMap, peer: &SocketAddr, method: &str) -> Response {
    let tok = random_token(32);
    let ua = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let ip = client_ip(headers, peer);
    let th = hash_token(&tok);
    st.db.session_create(&th, ua, &ip, method);
    // A fresh credential login also counts as a step-up.
    st.db.session_stepup(&th, now() + STEPUP_SECS);
    st.db.audit(&ip, "login", method);
    let (origin, _) = request_origin(headers, peer, st.tls);
    let mut r = Json(json!({ "ok": true })).into_response();
    r.headers_mut().insert(header::SET_COOKIE, set_cookie(&tok, &origin, SESSION_MAX_IDLE));
    r
}

// ---------------- public endpoints ----------------

pub fn public_routes() -> Router<Shared> {
    Router::new()
        .route("/api/auth/status", get(status))
        .route("/api/auth/claim", post(claim))
        .route("/api/auth/login", post(login))
        .route("/api/auth/passkey/login/start", post(passkey_login_start))
        .route("/api/auth/passkey/login/finish", post(passkey_login_finish))
}

pub fn private_routes() -> Router<Shared> {
    Router::new()
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/stepup", post(stepup))
        .route("/api/auth/stepup/passkey/start", post(stepup_passkey_start))
        .route("/api/auth/stepup/passkey/finish", post(stepup_passkey_finish))
        .route("/api/auth/passkey/register/start", post(passkey_register_start))
        .route("/api/auth/passkey/register/finish", post(passkey_register_finish))
        .route("/api/auth/passkeys", get(passkeys))
        .route("/api/auth/passkeys/{id}", delete(passkey_delete))
        .route("/api/auth/password", post(change_password))
        .route("/api/auth/totp/setup", post(totp_setup))
        .route("/api/auth/totp/enable", post(totp_enable))
        .route("/api/auth/totp", delete(totp_disable))
        .route("/api/auth/tailscale", post(bind_tailscale).delete(unbind_tailscale))
        .route("/api/auth/sessions", get(sessions).delete(sessions_revoke_others))
        .route("/api/auth/sessions/{id}", delete(session_revoke))
}

async fn status(State(st): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Json<Value> {
    let claimed = st.db.get("claimed").is_some();
    let authed = cookie_value(&headers).map(|t| st.db.session_get(&hash_token(&t)).is_some()).unwrap_or(false);
    let ts = tailscale_identity(&st, &headers, peer).await;
    let owner = st.db.get("owner_login");
    let ts_owner = matches!((&ts, &owner), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b)) && st.config.read().tailscale.auto_login;
    let cfg = st.config.read();
    Json(json!({
        "claimed": claimed,
        "authenticated": authed || ts_owner,
        "has_password": st.db.get("password_hash").is_some(),
        "has_totp": st.db.get("totp_secret").is_some(),
        "passkeys": st.db.passkeys().len(),
        "tailscale_login": ts,
        "owner_login": if authed || ts_owner { owner } else { None },
        "pc_name": cfg.pc_name,
        "accent": cfg.accent,
        "version": env!("CARGO_PKG_VERSION"),
    }))
}

#[derive(Deserialize)]
struct ClaimReq {
    code: String,
    password: String,
}

async fn claim(State(st): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Json(r): Json<ClaimReq>) -> Response {
    if !origin_ok(&headers) {
        return deny(StatusCode::FORBIDDEN, "bad origin");
    }
    let ip = client_ip(&headers, &peer);
    if rate_limited(&st, &ip) {
        return deny(StatusCode::TOO_MANY_REQUESTS, "too many attempts, wait 15 minutes");
    }
    if st.db.get("claimed").is_some() {
        return deny(StatusCode::CONFLICT, "already claimed; run `lservice reset-owner` on the PC to start over");
    }
    let expected = st.db.get("claim_code").unwrap_or_default();
    let norm = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase();
    if expected.is_empty() || norm(&r.code) != norm(&expected) {
        record_failure(&st, &ip);
        return deny(StatusCode::UNAUTHORIZED, "wrong claim code");
    }
    if r.password.chars().count() < 8 {
        return deny(StatusCode::BAD_REQUEST, "password must be at least 8 characters");
    }
    let Ok(h) = hash_password(&r.password) else { return deny(StatusCode::INTERNAL_SERVER_ERROR, "hash failed") };
    st.db.set("password_hash", &h);
    if let Some(login) = tailscale_identity(&st, &headers, peer).await {
        st.db.set("owner_login", &login);
    }
    st.db.set("claimed", &now().to_string());
    st.db.del("claim_code");
    let _ = std::fs::remove_file(st.data.claim_code());
    st.db.audit(&ip, "claim", "instance claimed");
    start_session(&st, &headers, &peer, "claim")
}

#[derive(Deserialize)]
struct LoginReq {
    password: String,
    #[serde(default)]
    totp: String,
}

fn check_password_totp(st: &Shared, pw: &str, totp: &str) -> Result<(), &'static str> {
    let Some(h) = st.db.get("password_hash") else { return Err("no password set") };
    if !verify_password(pw, &h) {
        return Err("wrong password");
    }
    if let Some(secret) = st.db.get("totp_secret") {
        if totp.is_empty() {
            return Err("totp required");
        }
        if !totp_check(&secret, totp) {
            return Err("wrong code");
        }
    }
    Ok(())
}

fn totp_obj(secret_b32: &str) -> Option<totp_rs::TOTP> {
    let secret = totp_rs::Secret::Encoded(secret_b32.to_string()).to_bytes().ok()?;
    totp_rs::TOTP::new(totp_rs::Algorithm::SHA1, 6, 1, 30, secret, Some("LService".into()), "owner".into()).ok()
}

fn totp_check(secret_b32: &str, code: &str) -> bool {
    totp_obj(secret_b32).map(|t| t.check_current(code.trim()).unwrap_or(false)).unwrap_or(false)
}

async fn login(State(st): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Json(r): Json<LoginReq>) -> Response {
    if !origin_ok(&headers) {
        return deny(StatusCode::FORBIDDEN, "bad origin");
    }
    let ip = client_ip(&headers, &peer);
    if rate_limited(&st, &ip) {
        return deny(StatusCode::TOO_MANY_REQUESTS, "too many attempts, wait 15 minutes");
    }
    match check_password_totp(&st, &r.password, &r.totp) {
        Ok(()) => start_session(&st, &headers, &peer, "password"),
        Err("totp required") => deny(StatusCode::UNAUTHORIZED, "totp required"),
        Err(e) => {
            record_failure(&st, &ip);
            st.db.audit(&ip, "login_failed", e);
            deny(StatusCode::UNAUTHORIZED, e)
        }
    }
}

async fn logout(State(st): State<Shared>, axum::Extension(ctx): axum::Extension<Ctx>) -> Response {
    st.db.session_delete(&ctx.token_hash);
    let mut r = Json(json!({ "ok": true })).into_response();
    r.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_static("ls_session=; Path=/; Max-Age=0"));
    r
}

// ---------------- passkeys ----------------

fn passkey_request_options(st: &Shared, rp_id: &str) -> Value {
    let (id, chal) = new_challenge(st);
    let allow: Vec<Value> = st.db.passkeys().iter().map(|p| json!({ "type": "public-key", "id": p.id })).collect();
    json!({
        "challenge_id": id,
        "publicKey": { "challenge": chal, "rpId": rp_id, "allowCredentials": allow, "userVerification": "preferred", "timeout": 60000 }
    })
}

#[derive(Deserialize)]
struct AssertionReq {
    challenge_id: String,
    id: String,
    client_data: String,
    authenticator_data: String,
    signature: String,
}

fn verify_assertion(st: &Shared, headers: &HeaderMap, peer: &SocketAddr, r: &AssertionReq) -> anyhow::Result<()> {
    let chal = take_challenge(st, &r.challenge_id).ok_or_else(|| anyhow::anyhow!("challenge expired"))?;
    let pk = st.db.passkeys().into_iter().find(|p| p.id == r.id).ok_or_else(|| anyhow::anyhow!("unknown passkey"))?;
    let (origin, rp_id) = request_origin(headers, peer, st.tls);
    let count = webauthn::finish_assertion(&r.client_data, &r.authenticator_data, &r.signature, &chal, &origin, &rp_id, &pk.public_key, pk.sign_count)?;
    st.db.passkey_used(&pk.id, count);
    Ok(())
}

async fn passkey_login_start(State(st): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Response {
    if st.db.passkeys().is_empty() {
        return deny(StatusCode::NOT_FOUND, "no passkeys registered");
    }
    let (_, rp_id) = request_origin(&headers, &peer, st.tls);
    Json(passkey_request_options(&st, &rp_id)).into_response()
}

async fn passkey_login_finish(State(st): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Json(r): Json<AssertionReq>) -> Response {
    if !origin_ok(&headers) {
        return deny(StatusCode::FORBIDDEN, "bad origin");
    }
    let ip = client_ip(&headers, &peer);
    if rate_limited(&st, &ip) {
        return deny(StatusCode::TOO_MANY_REQUESTS, "too many attempts");
    }
    match verify_assertion(&st, &headers, &peer, &r) {
        Ok(()) => start_session(&st, &headers, &peer, "passkey"),
        Err(e) => {
            record_failure(&st, &ip);
            deny(StatusCode::UNAUTHORIZED, &e.to_string())
        }
    }
}

async fn passkey_register_start(State(st): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Json<Value> {
    let (origin, rp_id) = request_origin(&headers, &peer, st.tls);
    let (id, chal) = new_challenge(&st);
    let name = st.config.read().pc_name.clone();
    let exclude: Vec<Value> = st.db.passkeys().iter().map(|p| json!({ "type": "public-key", "id": p.id })).collect();
    Json(json!({
        "challenge_id": id,
        "origin": origin,
        "publicKey": {
            "challenge": chal,
            "rp": { "name": format!("LService · {name}"), "id": rp_id },
            "user": { "id": B64.encode(b"owner"), "name": format!("owner@{name}"), "displayName": "Owner" },
            "pubKeyCredParams": [ { "type": "public-key", "alg": -7 }, { "type": "public-key", "alg": -8 }, { "type": "public-key", "alg": -257 } ],
            "authenticatorSelection": { "residentKey": "preferred", "userVerification": "preferred" },
            "attestation": "none",
            "excludeCredentials": exclude,
            "timeout": 120000
        }
    }))
}

#[derive(Deserialize)]
struct RegisterReq {
    challenge_id: String,
    name: String,
    client_data: String,
    attestation_object: String,
}

async fn passkey_register_finish(
    State(st): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    axum::Extension(ctx): axum::Extension<Ctx>,
    headers: HeaderMap,
    Json(r): Json<RegisterReq>,
) -> Response {
    let Some(chal) = take_challenge(&st, &r.challenge_id) else { return deny(StatusCode::BAD_REQUEST, "challenge expired") };
    let (origin, rp_id) = request_origin(&headers, &peer, st.tls);
    match webauthn::finish_registration(&r.client_data, &r.attestation_object, &chal, &origin, &rp_id) {
        Ok(reg) => {
            let name = if r.name.trim().is_empty() { "Passkey".to_string() } else { r.name.trim().chars().take(60).collect() };
            st.db.passkey_add(&reg.cred_id, &name, &reg.cose_key, reg.sign_count);
            st.db.audit(&ctx.ip, "passkey_add", &name);
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => deny(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

async fn passkeys(State(st): State<Shared>) -> Json<Value> {
    Json(json!(st
        .db
        .passkeys()
        .iter()
        .map(|p| json!({ "id": p.id, "name": p.name, "created": p.created, "last_used": p.last_used }))
        .collect::<Vec<_>>()))
}

async fn passkey_delete(State(st): State<Shared>, axum::Extension(ctx): axum::Extension<Ctx>, Path(id): Path<String>) -> Response {
    if !ctx.stepped_up() {
        return stepup_required();
    }
    st.db.passkey_delete(&id);
    st.db.audit(&ctx.ip, "passkey_delete", &id);
    Json(json!({ "ok": true })).into_response()
}

// ---------------- step-up ----------------

pub fn stepup_required() -> Response {
    (StatusCode::FORBIDDEN, Json(json!({ "error": "stepup required", "stepup": true }))).into_response()
}

async fn stepup(State(st): State<Shared>, axum::Extension(ctx): axum::Extension<Ctx>, Json(r): Json<LoginReq>) -> Response {
    if rate_limited(&st, &ctx.ip) {
        return deny(StatusCode::TOO_MANY_REQUESTS, "too many attempts");
    }
    match check_password_totp(&st, &r.password, &r.totp) {
        Ok(()) => {
            st.db.session_stepup(&ctx.token_hash, now() + STEPUP_SECS);
            st.db.audit(&ctx.ip, "stepup", "password");
            Json(json!({ "ok": true, "until": now() + STEPUP_SECS })).into_response()
        }
        Err(e) => {
            if e != "totp required" {
                record_failure(&st, &ctx.ip);
            }
            deny(StatusCode::UNAUTHORIZED, e)
        }
    }
}

async fn stepup_passkey_start(State(st): State<Shared>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Response {
    if st.db.passkeys().is_empty() {
        return deny(StatusCode::NOT_FOUND, "no passkeys registered");
    }
    let (_, rp_id) = request_origin(&headers, &peer, st.tls);
    Json(passkey_request_options(&st, &rp_id)).into_response()
}

async fn stepup_passkey_finish(
    State(st): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    axum::Extension(ctx): axum::Extension<Ctx>,
    headers: HeaderMap,
    Json(r): Json<AssertionReq>,
) -> Response {
    match verify_assertion(&st, &headers, &peer, &r) {
        Ok(()) => {
            st.db.session_stepup(&ctx.token_hash, now() + STEPUP_SECS);
            st.db.audit(&ctx.ip, "stepup", "passkey");
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => deny(StatusCode::UNAUTHORIZED, &e.to_string()),
    }
}

// ---------------- password / totp / tailscale binding ----------------

#[derive(Deserialize)]
struct PwChange {
    password: String,
}

async fn change_password(State(st): State<Shared>, axum::Extension(ctx): axum::Extension<Ctx>, Json(r): Json<PwChange>) -> Response {
    if !ctx.stepped_up() {
        return stepup_required();
    }
    if r.password.chars().count() < 8 {
        return deny(StatusCode::BAD_REQUEST, "password must be at least 8 characters");
    }
    match hash_password(&r.password) {
        Ok(h) => {
            st.db.set("password_hash", &h);
            st.db.audit(&ctx.ip, "password_change", "");
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => deny(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn totp_setup(State(st): State<Shared>, axum::Extension(ctx): axum::Extension<Ctx>) -> Response {
    if !ctx.stepped_up() {
        return stepup_required();
    }
    let secret = totp_rs::Secret::generate_secret().to_encoded().to_string();
    let Some(t) = totp_obj(&secret) else { return deny(StatusCode::INTERNAL_SERVER_ERROR, "totp") };
    *st.auth.pending_totp.lock() = Some(secret.clone());
    let qr = t.get_qr_base64().unwrap_or_default();
    Json(json!({ "secret": secret, "url": t.get_url(), "qr_png_base64": qr })).into_response()
}

#[derive(Deserialize)]
struct TotpEnable {
    code: String,
}

async fn totp_enable(State(st): State<Shared>, axum::Extension(ctx): axum::Extension<Ctx>, Json(r): Json<TotpEnable>) -> Response {
    let Some(secret) = st.auth.pending_totp.lock().clone() else { return deny(StatusCode::BAD_REQUEST, "run setup first") };
    if !totp_check(&secret, &r.code) {
        return deny(StatusCode::BAD_REQUEST, "wrong code");
    }
    st.db.set("totp_secret", &secret);
    *st.auth.pending_totp.lock() = None;
    st.db.audit(&ctx.ip, "totp_enable", "");
    Json(json!({ "ok": true })).into_response()
}

async fn totp_disable(State(st): State<Shared>, axum::Extension(ctx): axum::Extension<Ctx>) -> Response {
    if !ctx.stepped_up() {
        return stepup_required();
    }
    st.db.del("totp_secret");
    st.db.audit(&ctx.ip, "totp_disable", "");
    Json(json!({ "ok": true })).into_response()
}

async fn bind_tailscale(
    State(st): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    axum::Extension(ctx): axum::Extension<Ctx>,
    headers: HeaderMap,
) -> Response {
    if !ctx.stepped_up() {
        return stepup_required();
    }
    match tailscale_identity(&st, &headers, peer).await {
        Some(login) => {
            st.db.set("owner_login", &login);
            st.db.audit(&ctx.ip, "tailscale_bind", &login);
            Json(json!({ "ok": true, "login": login })).into_response()
        }
        None => deny(StatusCode::BAD_REQUEST, "this request has no Tailscale identity; open LService through its tailnet address"),
    }
}

async fn unbind_tailscale(State(st): State<Shared>, axum::Extension(ctx): axum::Extension<Ctx>) -> Response {
    if !ctx.stepped_up() {
        return stepup_required();
    }
    st.db.del("owner_login");
    st.db.audit(&ctx.ip, "tailscale_unbind", "");
    Json(json!({ "ok": true })).into_response()
}

async fn sessions(State(st): State<Shared>, axum::Extension(ctx): axum::Extension<Ctx>) -> Json<Value> {
    let cur = &ctx.token_hash[..16];
    Json(json!(st
        .db
        .sessions_list()
        .into_iter()
        .map(|s| {
            let current = s.id == cur;
            let mut v = serde_json::to_value(s).unwrap();
            v["current"] = json!(current);
            v
        })
        .collect::<Vec<_>>()))
}

async fn session_revoke(State(st): State<Shared>, axum::Extension(ctx): axum::Extension<Ctx>, Path(id): Path<String>) -> Json<Value> {
    st.db.session_delete_prefix(&id);
    st.db.audit(&ctx.ip, "session_revoke", &id);
    Json(json!({ "ok": true }))
}

async fn sessions_revoke_others(State(st): State<Shared>, axum::Extension(ctx): axum::Extension<Ctx>) -> Json<Value> {
    for s in st.db.sessions_list() {
        if s.id != ctx.token_hash[..16] {
            st.db.session_delete_prefix(&s.id);
        }
    }
    st.db.audit(&ctx.ip, "session_revoke", "all others");
    Json(json!({ "ok": true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_roundtrip() {
        let h = hash_password("correct horse").unwrap();
        assert!(verify_password("correct horse", &h));
        assert!(!verify_password("wrong", &h));
    }
    #[test]
    fn host_parsing() {
        assert_eq!(host_without_port("pc.tail.ts.net"), "pc.tail.ts.net");
        assert_eq!(host_without_port("localhost:7820"), "localhost");
        assert_eq!(host_without_port("[::1]:7820"), "::1");
    }
    #[test]
    fn origin_check() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, "pc.ts.net".parse().unwrap());
        assert!(!origin_ok(&h));
        h.insert(header::ORIGIN, "https://pc.ts.net".parse().unwrap());
        assert!(origin_ok(&h));
        h.insert(header::ORIGIN, "https://evil.com".parse().unwrap());
        assert!(!origin_ok(&h));
    }
}
