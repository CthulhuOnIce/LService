//! Embedded web UI, generated PWA manifest and icons.
use crate::state::Shared;
use axum::{
    extract::{Path, State},
    http::{header, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use rust_embed::RustEmbed;
use serde_json::json;

#[derive(RustEmbed)]
#[folder = "../web/dist/"]
struct Assets;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/manifest.webmanifest", get(manifest))
        .route("/icon/{file}", get(icon))
        .fallback(static_file)
}

async fn manifest(State(st): State<Shared>) -> Response {
    let cfg = st.config.read().clone();
    let v = crate::state::version_tag();
    let mut shortcuts = vec![
        json!({ "name": "Desktop", "url": "/desktop", "icons": [{ "src": format!("/icon/192.png?v={v}"), "sizes": "192x192" }] }),
        json!({ "name": "Terminal", "url": "/terminal" }),
        json!({ "name": "Files", "url": "/files" }),
    ];
    for a in st.actions.list().into_iter().filter(|a| a.pinned).take(4) {
        shortcuts.push(json!({ "name": a.name, "url": format!("/run/{}", a.id) }));
    }
    let body = json!({
        "id": "/",
        "name": cfg.pc_name,
        "short_name": cfg.pc_name.chars().take(12).collect::<String>(),
        "description": format!("LService remote access for {}", cfg.pc_name),
        "start_url": "/?source=pwa",
        "scope": "/",
        "display": "standalone",
        "display_override": ["window-controls-overlay", "standalone"],
        "orientation": "any",
        "background_color": "#0e1116",
        "theme_color": cfg.accent,
        "icons": [
            { "src": format!("/icon/192.png?v={v}"), "sizes": "192x192", "type": "image/png", "purpose": "any" },
            { "src": format!("/icon/512.png?v={v}"), "sizes": "512x512", "type": "image/png", "purpose": "any" },
            { "src": format!("/icon/maskable-512.png?v={v}"), "sizes": "512x512", "type": "image/png", "purpose": "maskable" },
            { "src": format!("/icon/icon.svg?v={v}"), "sizes": "any", "type": "image/svg+xml", "purpose": "any" }
        ],
        "shortcuts": shortcuts,
    });
    ([(header::CONTENT_TYPE, "application/manifest+json"), (header::CACHE_CONTROL, "no-cache")], Json(body)).into_response()
}

async fn icon(State(st): State<Shared>, Path(file): Path<String>) -> Response {
    let (accent, badge) = {
        let c = st.config.read();
        (c.accent.clone(), c.badge())
    };
    let png = |bytes: Vec<u8>| ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "public, max-age=86400")], bytes).into_response();
    match file.as_str() {
        "icon.svg" | "favicon.svg" => (
            [(header::CONTENT_TYPE, "image/svg+xml"), (header::CACHE_CONTROL, "public, max-age=86400")],
            crate::icon::render_svg(&accent, &badge),
        )
            .into_response(),
        "192.png" => png(crate::icon::render_png(192, &accent, &badge, false)),
        "512.png" => png(crate::icon::render_png(512, &accent, &badge, false)),
        "180.png" | "apple-touch-icon.png" => png(crate::icon::render_png(180, &accent, &badge, true)),
        "maskable-512.png" => png(crate::icon::render_png(512, &accent, &badge, true)),
        "32.png" => png(crate::icon::render_png(32, &accent, &badge, false)),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn static_file(State(st): State<Shared>, uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return (StatusCode::NOT_FOUND, Json(json!({ "error": "no such endpoint" }))).into_response();
    }
    if let Some(f) = Assets::get(path).filter(|_| !path.is_empty()) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
        return ([(header::CONTENT_TYPE, mime.as_ref().to_string()), (header::CACHE_CONTROL, cache.to_string())], f.data.into_owned())
            .into_response();
    }
    // SPA fallback: inject the PC name so the tab title is right before JS runs.
    match Assets::get("index.html") {
        Some(f) => {
            let name = st.config.read().pc_name.replace(['<', '>', '&'], "");
            let accent = st.config.read().accent.clone();
            let html = String::from_utf8_lossy(&f.data).replace("%PC_NAME%", &name).replace("%ACCENT%", &accent);
            (
                [
                    (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                html,
            )
                .into_response()
        }
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            "LService web UI is not built. Run `npm run build` in web/ and rebuild the agent.",
        )
            .into_response(),
    }
}
