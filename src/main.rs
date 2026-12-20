use clap::{Parser, Subcommand};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoServerBuilder;
use hyper_util::service::TowerToHyperService;
use serde_json::json;
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsAcceptor;
use tracing::{debug, info, warn};
use uzilibrary::auth::AuthManager;
use uzilibrary::tls::{detect_lan_ip, load_or_generate_tls_config};
use uzilibrary::{create_app_state_with_security, routes, tray};

#[derive(Parser, Debug)]
#[command(
    name = "uzilibrary",
    version,
    about = "Uzi Library high-performance Rust server (HTTPS + 6-digit PIN + D-Bus tray)"
)]
struct Cli {
    /// Host address to bind (default: dual-stack IPv4+IPv6 on ::)
    #[arg(long, global = true, default_value = "0.0.0.0")]
    host: String,

    /// Port to listen on
    #[arg(long, short, global = true, default_value_t = 8000)]
    port: u16,

    /// Disable native system tray indicator
    #[arg(long, global = true, default_value_t = false)]
    no_tray: bool,

    /// Disable HTTPS (TLS 1.3/1.2) and serve plain HTTP
    #[arg(long, global = true, default_value_t = false)]
    no_tls: bool,

    /// Disable 6-digit PIN authentication
    #[arg(long, global = true, default_value_t = false)]
    no_pin: bool,

    /// Optional custom path to library.db
    #[arg(long, global = true)]
    db: Option<PathBuf>,

    /// Output structured JSON (for pin / reset-pin commands)
    #[arg(long, global = true, default_value_t = false)]
    json: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run the UziLibrary HTTPS web server and system tray (default)
    Serve,
    /// Show the Web UI HTTPS URL and 6-digit pairing PIN
    Pin,
    /// Rotate the 6-digit pairing PIN and revoke all paired browser sessions
    #[command(name = "reset-pin")]
    ResetPin,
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

fn env_flag_true(name: &str) -> bool {
    std::env::var(name)
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

fn detect_project_root() -> PathBuf {
    if let Ok(env_root) = std::env::var("UZILIBRARY_PROJECT_ROOT")
        && !env_root.trim().is_empty()
    {
        return PathBuf::from(env_root);
    }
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
        let addr_v4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
        let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
        socket.set_reuse_address(true)?;
        socket.bind(&addr_v4.into())?;
        socket.listen(2048)?;
        socket.set_nonblocking(true)?;
        let std_listener: std::net::TcpListener = socket.into();
        return tokio::net::TcpListener::from_std(std_listener);
    }

    let ip: IpAddr = host.parse().unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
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

async fn redirect_http_to_https(mut stream: TcpStream, port: u16) {
    let mut buf = [0u8; 2048];
    let n = match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await {
        Ok(Ok(n)) => n,
        _ => 0,
    };
    let req = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req.lines();
    let target = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .filter(|p| p.starts_with('/'))
        .unwrap_or("/");
    let host = lines
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.eq_ignore_ascii_case("host") {
                Some(v.trim().to_string())
            } else {
                None
            }
        })
        .unwrap_or_else(|| {
            let ip = detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
            format!("{ip}:{port}")
        });
    let location = format!("https://{host}{target}");
    let body = format!("Redirecting to {location}\n");
    let resp = format!(
        "HTTP/1.1 302 Found\r\n\
         Location: {location}\r\n\
         Content-Type: text/plain\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
    let _ = stream.shutdown().await;
}

fn run_pin_cmd(rotate: bool, tls_enabled: bool, require_pin: bool, port: u16, as_json: bool) {
    let auth = match AuthManager::load_or_create() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Error loading auth credentials: {e}");
            std::process::exit(1);
        }
    };

    let pin = if rotate {
        match auth.rotate() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("Error rotating PIN: {e}");
                std::process::exit(1);
            }
        }
    } else {
        auth.pin()
    };

    let scheme = if tls_enabled { "https" } else { "http" };
    let ip = detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
    let url = format!("{scheme}://{ip}:{port}");

    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "url": url,
                "pin": pin,
                "rotated": rotate,
                "require_pin": require_pin,
                "tls": tls_enabled,
            }))
            .unwrap()
        );
    } else {
        if rotate {
            println!("Pairing PIN rotated (previous browser sessions revoked).");
        }
        println!("Web UI URL:  {url}");
        println!("Pairing PIN: {pin}");
    }
}

#[tokio::main]
async fn main() {
    let project_root = detect_project_root();
    load_dotenv(&project_root.join(".env"));

    let cli = Cli::parse();
    let tls_enabled = !cli.no_tls && !env_flag_true("UZILIBRARY_NO_TLS");
    let require_pin = !cli.no_pin && !env_flag_true("UZILIBRARY_NO_PIN");

    match cli.command {
        Some(Commands::Pin) => {
            run_pin_cmd(false, tls_enabled, require_pin, cli.port, cli.json);
            return;
        }
        Some(Commands::ResetPin) => {
            run_pin_cmd(true, tls_enabled, require_pin, cli.port, cli.json);
            return;
        }
        None | Some(Commands::Serve) => {}
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let auth = match AuthManager::load_or_create() {
        Ok(a) => Arc::new(a),
        Err(e) => {
            eprintln!("Fatal auth initialization error: {e}");
            std::process::exit(1);
        }
    };

    let tls_acceptor = if tls_enabled {
        match load_or_generate_tls_config() {
            Ok(cfg) => Some(TlsAcceptor::from(cfg)),
            Err(e) => {
                eprintln!("Fatal TLS initialization error: {e}");
                std::process::exit(1);
            }
        }
    } else {
        None
    };

    let cache_dir = project_root.join(".cache");
    let db_path = cli.db.unwrap_or_else(|| cache_dir.join("library.db"));
    let covers_dir = cache_dir.join("covers");
    let tts_cache_dir = project_root.join("data").join("tts_cache");

    let state = match create_app_state_with_security(
        project_root.clone(),
        db_path,
        covers_dir,
        tts_cache_dir,
        true,
        auth,
        require_pin,
        tls_enabled,
    ) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Fatal startup error: {e}");
            std::process::exit(1);
        }
    };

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

    let initial_web_enabled = load_web_enabled_pref();
    let app = routes::build_router(state.clone());

    let mut web_handle = if initial_web_enabled {
        match spawn_web_listener(
            &cli.host,
            cli.port,
            tls_enabled,
            require_pin,
            app.clone(),
            tls_acceptor.clone(),
        ) {
            Ok(h) => Some(h),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
    } else {
        info!("UziLibrary Web UI disabled by saved preference; toggleable live from tray.");
        None
    };

    let (web_state_tx, web_state_rx) = tokio::sync::watch::channel(web_handle.is_some());
    let (web_cmd_tx, mut web_cmd_rx) = tokio::sync::mpsc::unbounded_channel::<bool>();

    if !cli.no_tray {
        let tray_state = state.clone();
        let tray_port = cli.port;
        tokio::spawn(async move {
            tray::run_tray(tray_state, tray_port, web_cmd_tx, web_state_rx).await;
        });
    }

    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            _ = &mut shutdown => break,
            Some(want_on) = web_cmd_rx.recv() => {
                let now_on = if want_on {
                    if web_handle.is_some() {
                        true
                    } else {
                        match spawn_web_listener(
                            &cli.host,
                            cli.port,
                            tls_enabled,
                            require_pin,
                            app.clone(),
                            tls_acceptor.clone(),
                        ) {
                            Ok(h) => {
                                web_handle = Some(h);
                                true
                            }
                            Err(e) => {
                                warn!("Failed starting UziLibrary web server: {e}");
                                false
                            }
                        }
                    }
                } else {
                    if let Some((tx, task)) = web_handle.take() {
                        let _ = tx.send(true);
                        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
                        info!("UziLibrary Web UI server stopped via tray.");
                    }
                    false
                };
                save_web_enabled_pref(now_on);
                let _ = web_state_tx.send(now_on);
                state.tray_notify.notify_one();
            }
        }
    }

    if let Some((tx, task)) = web_handle.take() {
        let _ = tx.send(true);
        let _ = tokio::time::timeout(Duration::from_secs(2), task).await;
    }
}

fn web_enabled_pref_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return PathBuf::from(xdg).join("uzilibrary").join("web_enabled");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home)
        .join(".config")
        .join("uzilibrary")
        .join("web_enabled")
}

fn load_web_enabled_pref() -> bool {
    let path = web_enabled_pref_path();
    match std::fs::read_to_string(&path) {
        Ok(raw) => !matches!(raw.trim().to_lowercase().as_str(), "0" | "false" | "no" | "off"),
        Err(_) => true,
    }
}

fn save_web_enabled_pref(enabled: bool) {
    let path = web_enabled_pref_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&path, if enabled { "true\n" } else { "false\n" });
}

fn spawn_web_listener(
    host: &str,
    port: u16,
    tls_enabled: bool,
    require_pin: bool,
    app: axum::Router,
    tls_acceptor: Option<TlsAcceptor>,
) -> Result<(tokio::sync::watch::Sender<bool>, tokio::task::JoinHandle<()>), String> {
    let listener = bind_listener(host, port).map_err(|e| format!("Failed binding {host}:{port}: {e}"))?;
    let scheme = if tls_enabled { "https" } else { "http" };
    let lan_ip = detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
    info!(
        "UziLibrary Rust server listening on {scheme}://{lan_ip}:{port} (TLS={tls_enabled}, PIN={require_pin})"
    );

    let (tx, mut rx) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                _ = rx.changed() => break,
                res = listener.accept() => res,
            };

            let (stream, peer) = match accepted {
                Ok(pair) => pair,
                Err(e) => {
                    warn!("Accept error: {e}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
            };

            let _ = stream.set_nodelay(true);
            let router_c = app.clone();
            let acceptor_c = tls_acceptor.clone();

            tokio::spawn(async move {
                let service = TowerToHyperService::new(router_c);
                let builder = AutoServerBuilder::new(TokioExecutor::new());

                let Some(acceptor) = acceptor_c else {
                    if let Err(e) = builder
                        .serve_connection_with_upgrades(TokioIo::new(stream), service)
                        .await
                    {
                        debug!("HTTP connection error from {peer}: {e}");
                    }
                    return;
                };

                let mut first = [0u8; 1];
                match tokio::time::timeout(Duration::from_secs(5), stream.peek(&mut first)).await {
                    Ok(Ok(1)) if first[0] != 0x16 => {
                        redirect_http_to_https(stream, port).await;
                        return;
                    }
                    Ok(Ok(1)) => {}
                    _ => return,
                }

                let tls_stream =
                    match tokio::time::timeout(Duration::from_secs(10), acceptor.accept(stream)).await {
                        Ok(Ok(s)) => s,
                        Ok(Err(err)) => {
                            debug!("TLS handshake error from {peer}: {err}");
                            return;
                        }
                        Err(_) => {
                            debug!("TLS handshake timed out from {peer}");
                            return;
                        }
                    };

                if let Err(e) = builder
                    .serve_connection_with_upgrades(TokioIo::new(tls_stream), service)
                    .await
                {
                    debug!("HTTPS connection error from {peer}: {e}");
                }
            });
        }
    });
    Ok((tx, task))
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
