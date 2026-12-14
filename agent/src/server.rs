//! HTTP server assembly and lifecycle.
use tower_http::compression::Predicate as _;
use crate::{auth, config::Config, db::Db, paths::DataDir, state::AppState, state::Shared};
use axum::{middleware, Router};
use parking_lot::RwLock;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tower_http::compression::CompressionLayer;
use tower_http::set_header::SetResponseHeaderLayer;

pub fn open_state(data_dir: PathBuf, bind: Option<String>, port: Option<u16>) -> anyhow::Result<Shared> {
    let data = DataDir::new(data_dir)?;
    let mut config = Config::load(&data.config())?;
    if let Some(b) = bind {
        config.bind = b;
    }
    if let Some(p) = port {
        config.port = p;
    }
    let db = Db::open(&data.db())?;
    let events = crate::events::Events::new();
    let port = config.port;
    let tls = !config.tls.cert.is_empty() && !config.tls.key.is_empty();
    let actions = crate::actions::Actions::new(data.apps(), events.clone());
    let terminals = crate::shell::Terminals::new(config.terminal.scrollback_bytes);
    Ok(Arc::new(AppState {
        config: RwLock::new(config),
        db,
        events: events.clone(),
        auth: Default::default(),
        tailscale: Default::default(),
        terminals,
        fs_jobs: crate::fs::FsJobs::new(events.clone()),
        actions,
        desktop: crate::desktop::DesktopHub::new(events),
        sysmon: crate::sysmon::SysMon::new(),
        started: Instant::now(),
        port,
        tls,
        data,
    }))
}

pub fn router(st: Shared) -> Router {
    let private = Router::new()
        .merge(auth::private_routes())
        .merge(crate::api::routes())
        .layer(middleware::from_fn_with_state(st.clone(), auth::require));
    Router::new()
        .merge(auth::public_routes())
        .merge(crate::api::public_routes())
        .merge(private)
        .merge(crate::web::routes())
        .layer(CompressionLayer::new().gzip(true).compress_when(tower_http::compression::predicate::SizeAbove::new(1024).and(tower_http::compression::predicate::NotForContentType::new("application/octet-stream")).and(tower_http::compression::predicate::NotForContentType::IMAGES)))
        .layer(SetResponseHeaderLayer::if_not_present(
            axum::http::header::HeaderName::from_static("x-content-type-options"),
            axum::http::HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            axum::http::header::HeaderName::from_static("referrer-policy"),
            axum::http::HeaderValue::from_static("same-origin"),
        ))
        .layer(SetResponseHeaderLayer::if_not_present(
            axum::http::header::CONTENT_SECURITY_POLICY,
            axum::http::HeaderValue::from_static(
                "default-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; worker-src 'self' blob:; frame-src 'self' blob:; frame-ancestors 'self'; object-src 'none'; base-uri 'self'",
            ),
        ))
        .with_state(st)
}

pub fn run_blocking(data_dir: PathBuf, bind: Option<String>, port: Option<u16>, shutdown: Option<tokio::sync::oneshot::Receiver<()>>) -> anyhow::Result<()> {
    crate::update::cleanup_old();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(4).thread_name("lservice").build()?;
    rt.block_on(serve(data_dir, bind, port, shutdown))
}

pub async fn serve(data_dir: PathBuf, bind: Option<String>, port: Option<u16>, shutdown: Option<tokio::sync::oneshot::Receiver<()>>) -> anyhow::Result<()> {
    let st = open_state(data_dir, bind, port)?;
    if let Some(code) = auth::ensure_claim_code(&st) {
        tracing::warn!("This LService instance is not claimed yet. Open it in a browser and enter the claim code: {code}");
        tracing::warn!("(also written to {})", st.data.claim_code().display());
    }
    spawn_background(st.clone());
    let (bind, port, cert, key) = {
        let c = st.config.read();
        (c.bind.clone(), c.port, c.tls.cert.clone(), c.tls.key.clone())
    };
    let addr: SocketAddr = format!("{}:{}", if bind.contains(':') && !bind.starts_with('[') { format!("[{bind}]") } else { bind.clone() }, port).parse()?;
    let app = router(st.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let shutdown_fut = async move {
        match shutdown {
            Some(rx) => {
                let _ = rx.await;
            }
            None => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
        tracing::info!("shutting down");
    };
    if st.tls {
        tracing::info!("LService listening on https://{addr}");
        let cfg = axum_server::tls_rustls::RustlsConfig::from_pem_file(cert, key).await?;
        let handle = axum_server::Handle::new();
        let h2 = handle.clone();
        tokio::spawn(async move {
            shutdown_fut.await;
            h2.graceful_shutdown(Some(Duration::from_secs(3)));
        });
        axum_server::bind_rustls(addr, cfg).handle(handle).serve(app).await?;
    } else {
        tracing::info!("LService listening on http://{addr}");
        let listener = tokio::net::TcpListener::bind(addr).await?;
        axum::serve(listener, app).with_graceful_shutdown(shutdown_fut).await?;
    }
    st.desktop.shutdown();
    Ok(())
}

fn spawn_background(st: Shared) {
    // session pruning
    let s = st.clone();
    tokio::spawn(async move {
        loop {
            s.db.sessions_prune(30 * 24 * 3600);
            tokio::time::sleep(Duration::from_secs(3600)).await;
        }
    });
    // terminal idle reaper
    let s = st.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let mins = s.config.read().terminal.idle_timeout_min;
            s.terminals.reap_idle(mins);
        }
    });
    // action schedules
    crate::actions::spawn_scheduler(st.clone());
    // system metrics sampler (only does work while subscribed)
    st.sysmon.spawn_sampler();
    // update check
    crate::update::spawn_checker(st.clone());
    // desktop hub (Windows: watches sessions and keeps helpers alive)
    st.desktop.start(st.clone());
}
