use std::net::SocketAddr;

use tokio_util::sync::CancellationToken;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt::init();
    let bind_addr: SocketAddr = std::env::var("HOLLOWSEND_SIGNAL_BIND")
        .unwrap_or_else(|_| "0.0.0.0:48730".to_string())
        .parse()?;

    let cancel = CancellationToken::new();
    let addr = hs_signaling::run_signaling_server(bind_addr, cancel.clone()).await?;
    hs_signaling::log_startup(addr);

    tokio::signal::ctrl_c().await?;
    cancel.cancel();
    Ok(())
}
