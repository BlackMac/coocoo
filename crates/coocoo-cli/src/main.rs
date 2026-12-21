//! `coocoo` — headless daemon and CLI.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use coocoo_core::network::{self, Candidate};
use coocoo_core::{Config, Daemon, DaemonOptions, ListenOverride, loopback};
use coocoo_proto::Paths;

#[derive(Parser)]
#[command(name = "coocoo", version, about = "Coocoo agentic development environment — daemon and CLI")]
struct Cli {
    /// Keep config, data and cache under DIR (like `COOCOO_HOME`); lets several daemons share a machine.
    #[arg(long, global = true, value_name = "DIR")]
    home: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon in the foreground (default).
    Serve {
        /// Listen address, overriding `listen` in config.toml (e.g. `0.0.0.0:7421`).
        #[arg(long, value_name = "ADDR")]
        listen: Option<SocketAddr>,
    },
    /// Print this daemon's access token.
    Token,
    /// Print a link + QR code to open the web UI from a phone or another machine.
    Pair {
        /// Address to put in the link (default: the addresses other devices can reach, LAN first).
        #[arg(long, value_name = "HOST")]
        address: Option<String>,
    },
    /// Check whether the daemon is running (GET /api/health); exit status 1 when it is not.
    Status {
        /// Address to probe instead of the running daemon's (or `listen` from config.toml).
        #[arg(long, value_name = "ADDR")]
        listen: Option<SocketAddr>,
    },
    /// Print the version.
    Version,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(home) = &cli.home {
        let home = std::path::absolute(home).unwrap_or_else(|_| home.clone());
        // SAFETY: still single-threaded — no runtime or other threads exist yet. Exported so
        // child processes (omp, and the `coocoo` it may call) agree on the same home.
        unsafe { std::env::set_var("COOCOO_HOME", home) };
    }
    let paths = Paths::from_env();
    let result = match cli.command.unwrap_or(Command::Serve { listen: None }) {
        Command::Serve { listen } => serve(paths, listen),
        Command::Token => token(&paths),
        Command::Pair { address } => pair(&paths, address),
        Command::Status { listen } => status(&paths, listen),
        Command::Version => {
            println!("coocoo {}", env!("CARGO_PKG_VERSION"));
            Ok(ExitCode::SUCCESS)
        }
    };
    match result {
        Ok(code) => code,
        Err(err) => {
            eprintln!("coocoo: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn serve(paths: Paths, listen: Option<SocketAddr>) -> anyhow::Result<ExitCode> {
    init_tracing();
    // Before any child process exists, so agents, terminals and Chromium get their own leaves.
    match coocoo_proto::cgroup::init() {
        Ok(Some(root)) => tracing::info!(cgroup = %root.display(), "workload cgroups enabled"),
        Ok(None) => {}
        Err(err) => tracing::warn!(%err, "cannot set up workload cgroups; everything stays in the daemon's cgroup"),
    }
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4));
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .thread_name("coocoo")
        .enable_all()
        .build()
        .context("starting async runtime")?;
    runtime.block_on(async {
        let daemon = Daemon::start(DaemonOptions { paths, listen: listen.map(ListenOverride::CommandLine) }).await?;
        let addr = daemon.local_addr();
        eprintln!("coocoo {} listening on {addr} (host {})", env!("CARGO_PKG_VERSION"), daemon.host_id);
        if addr.ip().is_loopback() {
            eprintln!("loopback only — run `coocoo pair` for phone/LAN access options");
        }
        wait_for_signal().await;
        // A stop is usually a restart (redeploy): let running agents pause first. A second
        // signal stops right away.
        tokio::select! {
            () = daemon.drain() => {}
            () = wait_for_signal() => tracing::warn!("second signal: stopping without waiting for agents"),
        }
        daemon.shutdown().await;
        anyhow::Ok(())
    })?;
    // Do not wait for lingering blocking tasks (e.g. a stuck child-process reader).
    runtime.shutdown_timeout(Duration::from_secs(2));
    Ok(ExitCode::SUCCESS)
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter = std::env::var("COOCOO_LOG")
        .ok()
        .or_else(|| std::env::var("RUST_LOG").ok())
        .and_then(|spec| EnvFilter::try_new(spec).ok())
        .unwrap_or_else(|| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).with_target(false).init();
}

async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

fn token(paths: &Paths) -> anyhow::Result<ExitCode> {
    let config = Config::load_or_create(paths)?;
    println!("{}", config.token);
    Ok(ExitCode::SUCCESS)
}

/// Where this home's daemon listens: the address the running daemon recorded (it may have been
/// started with `--listen`), when it answers as this host; else `listen` from config.toml.
fn listen_addr(paths: &Paths, config: &Config) -> SocketAddr {
    std::fs::read_to_string(paths.listen_file())
        .ok()
        .and_then(|s| s.trim().parse::<SocketAddr>().ok())
        .filter(|addr| {
            health(loopback(*addr))
                .ok()
                .and_then(|body| serde_json::from_str::<serde_json::Value>(&body).ok())
                .is_some_and(|v| v.get("hostId").and_then(|h| h.as_str()) == Some(config.host_id.as_str()))
        })
        .unwrap_or(config.listen)
}

fn pair(paths: &Paths, address: Option<String>) -> anyhow::Result<ExitCode> {
    let config = Config::load_or_create(paths)?;
    let listen = listen_addr(paths, &config);
    let port = listen.port();
    if !network::is_network(listen) {
        eprintln!(
            "This daemon listens on {listen}: only this computer can reach it, so there is no link for other devices.\n\
             Switch on \"Allow access from other devices\" in Hosts & Settings → Web & phone access,\n\
             set `listen = \"0.0.0.0:{port}\"` in {} and restart, or run `coocoo serve --listen 0.0.0.0:{port}`.\n\
             Over SSH instead: `ssh -L {port}:127.0.0.1:{port} <this-host>`, then open http://127.0.0.1:{port}/#token=… there.",
            Config::path(paths).display()
        );
        if address.is_none() {
            return Ok(ExitCode::FAILURE);
        }
    }
    let links: Vec<String> = match address {
        Some(host) => {
            let host = host.trim_start_matches('[').trim_end_matches(']').to_owned();
            vec![Candidate { host, kind: network::AddressKind::Other, interface: None }.url(port, &config.token)]
        }
        None => network::candidates(&network::interfaces(), network::route_ipv4(), listen)
            .iter()
            .map(|c| c.url(port, &config.token))
            .collect(),
    };
    let Some(first) = links.first() else {
        eprintln!("No network address found on this machine; pass one with --address.");
        return Ok(ExitCode::FAILURE);
    };
    let qr = qrcode::QrCode::new(first.as_bytes()).context("encoding QR code")?;
    let art = qr
        .render::<qrcode::render::unicode::Dense1x2>()
        .dark_color(qrcode::render::unicode::Dense1x2::Light)
        .light_color(qrcode::render::unicode::Dense1x2::Dark)
        .quiet_zone(true)
        .build();
    println!("{art}\n");
    println!("Open on your phone or another machine:\n  {first}\n");
    if links.len() > 1 {
        println!("Other addresses of this machine:");
        for link in &links[1..] {
            println!("  {link}");
        }
        println!();
    }
    println!("The link contains the access token and the connection is plain HTTP: use it on a trusted LAN or VPN.");
    Ok(ExitCode::SUCCESS)
}

fn status(paths: &Paths, listen: Option<SocketAddr>) -> anyhow::Result<ExitCode> {
    let config = Config::load_or_create(paths)?;
    let addr = loopback(listen.unwrap_or_else(|| listen_addr(paths, &config)));
    match health(addr) {
        Ok(body) => {
            let value: serde_json::Value = serde_json::from_str(&body).context("invalid /api/health response")?;
            let field = |k: &str| value.get(k).and_then(|v| v.as_str()).unwrap_or("?").to_owned();
            println!("running on {addr}: {} (host {}, version {})", field("name"), field("hostId"), field("version"));
            if value.get("hostId").and_then(|v| v.as_str()) != Some(config.host_id.as_str()) {
                eprintln!("warning: {addr} is served by a different coocoo home than {}", paths.config_dir.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(err) => {
            println!("not running on {addr} ({err:#})");
            Ok(ExitCode::FAILURE)
        }
    }
}

/// Minimal blocking `GET /api/health` (no HTTP client dependency for one request).
fn health(addr: SocketAddr) -> anyhow::Result<String> {
    let timeout = Duration::from_secs(3);
    let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    write!(stream, "GET /api/health HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\nConnection: close\r\n\r\n")?;
    let mut response = String::new();
    stream.take(64 * 1024).read_to_string(&mut response)?;
    let (head, body) = response.split_once("\r\n\r\n").context("malformed HTTP response")?;
    let status = head.split_whitespace().nth(1).unwrap_or_default();
    anyhow::ensure!(status == "200", "HTTP status {status}");
    Ok(body.to_owned())
}
