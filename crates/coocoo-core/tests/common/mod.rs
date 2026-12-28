//! What the test binaries share.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use coocoo_core::{Daemon, DaemonOptions, ListenOverride};
use coocoo_proto::Paths;

/// Start a daemon on `listen`; with port 0 on a free one outside the ephemeral range: no outgoing
/// connection takes it while the daemon restarts.
pub async fn start(paths: Paths, listen: &str) -> Arc<Daemon> {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    log();
    let mut addr: SocketAddr = listen.parse().unwrap();
    let any = addr.port() == 0;
    let first = (std::process::id() % 12_000) as u16;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        if any {
            addr.set_port(20_000 + (first + NEXT.fetch_add(1, Ordering::Relaxed)) % 12_000);
        }
        let options = DaemonOptions { paths: paths.clone(), listen: Some(ListenOverride::CommandLine(addr)) };
        match Daemon::start(options).await {
            Ok(daemon) => return daemon,
            // A process that was just forked still has the closed socket.
            Err(err) if err.to_string().contains("already in use") && tokio::time::Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(err) => panic!("{err:#}"),
        }
    }
}

/// Show what the daemons log with a test that fails; more of it with e.g. `RUST_LOG=coocoo=debug`.
pub fn log() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,coocoo_agents=info,coocoo_core=info".into());
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_test_writer().try_init();
}
