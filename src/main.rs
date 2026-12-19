use clap::Parser;
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use tracing::{info, warn};
use uzilibrary::{create_app_state, routes, tray};

#[derive(Parser, Debug)]
#[command(name = "uzilibrary", version, about = "Uzi Library high-performance Rust server")]
struct Cli {
    /// Host address to bind (default: dual-stack IPv4+IPv6 on ::)
    #[arg(long, default_value = "0.0.0.0")]
    host: String,

    /// Port to listen on
    #[arg(long, short, default_value_t = 8000)]
    port: u16,

    /// Disable native system tray indicator
    #[arg(long, default_value_t = false)]
    no_tray: bool,

    /// Optional custom path to library.db
    #[arg(long)]
    db: Option<PathBuf>,
}

fn load_dotenv(env_file: &Path) {
    let Ok(content) = std::fs::read_to_string(env_file) else {
        return;
    };
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim();
            let val = v.trim().trim_matches(|c| c == '\'' || c == '"');
            if !key.is_empty() && std::env::var_os(key).is_none() {
                // SAFETY: called at process startup before spawning worker threads
                unsafe {
                    std::env::set_var(key, val);
                }
            }
        }
    }
}

fn detect_project_root() -> PathBuf {
    if let Ok(cwd) = std::env::current_dir()
        && (cwd.join("client").is_dir() || cwd.join("icons").is_dir() || cwd.join(".cache").is_dir())
    {
        return cwd;
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1) {
            if ancestor.join("client").is_dir() || ancestor.join("icons").is_dir() {
                return ancestor.to_path_buf();
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn bind_listener(host: &str, port: u16) -> Result<tokio::net::TcpListener, std::io::Error> {
    // When host is 0.0.0.0 or ::, try dual-stack IPv6 (IPV6_V6ONLY = false) so both IPv4 & IPv6 work
    if host == "0.0.0.0" || host == "::" {
        let addr_v6 = SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), port);
        if let Ok(socket) = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP)) {
            let _ = socket.set_reuse_address(true);
            let _ = socket.set_only_v6(false);
            if socket.bind(&addr_v6.into()).is_ok() && socket.listen(2048).is_ok() {
                let _ = socket.set_nonblocking(true);
                let std_listener: std::net::TcpListener = socket.into();
                return tokio::net::TcpListener::from_std(std_listener);
            }
        }
        // Fallback to IPv4-only
        let addr_v4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
        let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
        socket.set_reuse_address(true)?;
        socket.bind(&addr_v4.into())?;
        socket.listen(2048)?;
        socket.set_nonblocking(true)?;
        let std_listener: std::net::TcpListener = socket.into();
        return tokio::net::TcpListener::from_std(std_listener);
    }

    let ip: IpAddr = host
        .parse()
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let addr = SocketAddr::new(ip, port);
    let domain = if ip.is_ipv6() {
        Domain::IPV6
    } else {
        Domain::IPV4
    };
    let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_reuse_address(true)?;
    socket.bind(&addr.into())?;
    socket.listen(2048)?;
    socket.set_nonblocking(true)?;
    let std_listener: std::net::TcpListener = socket.into();
    tokio::net::TcpListener::from_std(std_listener)
}

#[tokio::main]
async fn main() {
    let project_root = detect_project_root();
    load_dotenv(&project_root.join(".env"));

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();

    let cache_dir = project_root.join(".cache");
    let db_path = cli.db.unwrap_or_else(|| cache_dir.join("library.db"));
    let covers_dir = cache_dir.join("covers");
    let tts_cache_dir = project_root.join("data").join("tts_cache");

    let state = match create_app_state(project_root.clone(), db_path, covers_dir, tts_cache_dir, true)
    {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Fatal startup error: {e}");
            std::process::exit(1);
        }
    };

    // Startup discovery & cover pre-caching across all configured libraries
    let libs = state.scanner.get_libraries();
    let mut all_books = Vec::new();
    for lib in &libs {
        let mut lib_books = state.scanner.get_books(None, Some(&lib.id), false);
        all_books.append(&mut lib_books);
    }
    info!(
        "Discovered {} books across {} libraries.",
        all_books.len(),
        libs.len()
    );
    state.cover_mgr.pre_cache_all(all_books);

    // Start native system tray in background unless disabled
    if !cli.no_tray {
        let tray_state = state.clone();
        let tray_port = cli.port;
        tokio::spawn(async move {
            tray::run_tray(tray_state, tray_port).await;
        });
    }

    let app = routes::build_router(state);
    let listener = match bind_listener(&cli.host, cli.port) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("Failed binding {}:{}: {}", cli.host, cli.port, e);
            std::process::exit(1);
        }
    };

    let bound = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| format!("{}:{}", cli.host, cli.port));
    info!("UziLibrary Rust server listening on http://{bound}");

    if let Err(e) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
    {
        warn!("Server exited with error: {e}");
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    info!("Shutting down UziLibrary gracefully...");
}
