use std::process::ExitCode;

use tracing_subscriber::EnvFilter;
use yap_gateway::Config;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();
    let path = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("YAP_GATEWAY_CONFIG").ok())
        .unwrap_or_else(|| "gateway.toml".into());
    let cfg = match Config::load(&path) {
        Ok(cfg) => cfg,
        Err(err) => {
            tracing::error!("config error: {err}");
            return ExitCode::FAILURE;
        }
    };
    let listener = match tokio::net::TcpListener::bind(&cfg.listen).await {
        Ok(l) => l,
        Err(err) => {
            tracing::error!("cannot listen on {}: {err}", cfg.listen);
            return ExitCode::FAILURE;
        }
    };
    tracing::info!("listening on {}", cfg.listen);
    if let Err(err) = yap_gateway::serve(cfg, listener).await {
        tracing::error!("server error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
