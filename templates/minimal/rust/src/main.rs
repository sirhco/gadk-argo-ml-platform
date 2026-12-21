use service_starter::{AppState, build_router};
use std::env;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::signal;
use tracing::info;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let listen_addr = env::var("LISTEN_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let service_name = env::var("SERVICE_NAME").unwrap_or_else(|_| "service-starter".into());
    let git_sha =
        env::var("GIT_SHA").unwrap_or_else(|_| option_env!("GIT_SHA").unwrap_or("dev").into());
    let build_id =
        env::var("BUILD_ID").unwrap_or_else(|_| option_env!("BUILD_ID").unwrap_or("local").into());
    let otlp_endpoint = env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let export_secs: u64 = env::var("OTEL_EXPORT_INTERVAL_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&v| v > 0)
        .unwrap_or(15);

    let state = AppState::new(service_name, git_sha.clone(), build_id.clone());
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let export_handle = otlp_endpoint.clone().map(|ep| {
        let st = state.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(export_secs));
            ticker.tick().await;
            loop {
                tokio::select! {
                    _ = ticker.tick() => st.export_otlp_metrics(Some(&ep)).await,
                    _ = &mut stop_rx => break,
                }
            }
        })
    });

    let listener = TcpListener::bind(&listen_addr)
        .await
        .expect("bind listen addr");
    info!(listen_addr = %listen_addr, git_sha = %git_sha, build_id = %build_id, "service started");
    axum::serve(listener, build_router(state.clone()))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .expect("server exited abnormally");

    state.set_draining();
    let _ = stop_tx.send(());
    if let Some(h) = export_handle {
        let _ = h.await;
    }
    state.export_otlp_metrics(otlp_endpoint.as_deref()).await;
    info!("graceful shutdown complete");
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) = signal::unix::signal(signal::unix::SignalKind::terminate()) {
            sig.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
