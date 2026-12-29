use tracing_subscriber::{filter::filter_fn, prelude::*};
use zhenxin_server::{router, safe_log_metadata, Config};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .finish()
        .with(filter_fn(safe_log_metadata))
        .init();
    let config = Config::from_env()?;
    let addr = config.bind_addr;
    let app = router(config)?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "listening");
    axum::serve(listener, app).await?;
    Ok(())
}
