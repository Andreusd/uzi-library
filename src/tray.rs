//! Native Linux system tray indicator (StatusNotifierItem + DBusMenu) in pure Rust via `zbus`.
//! Event-driven idle handling: consumes ~0% CPU when idle instead of polling every 2s.

#[cfg(target_os = "linux")]
mod linux {
    use crate::state::AppState;
    use crate::tls::detect_lan_ip;
    use futures_util::StreamExt;
    use std::collections::HashMap;
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex as StdMutex};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tokio::sync::{mpsc, watch};
    use tracing::{debug, info, warn};
    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, StructureBuilder, Value};
    use zbus::{Connection, interface};

    const ACTIVITY_TIMEOUT_SECS: u64 = 120;

    // Fixed, non-overlapping DBusMenu item IDs
    const ID_HEADER: i32 = 1;
    const ID_STATUS: i32 = 2;
    const ID_SEP_TOP: i32 = 3;
    const ID_OPEN_FOLDER: i32 = 4;
    const ID_SEP_WEB: i32 = 5;
    const ID_TOGGLE_WEB: i32 = 14;
    const ID_OPEN_WEB: i32 = 6;
    const ID_PAIR_PIN: i32 = 7;
    const ID_RESET_PIN: i32 = 8;
    const ID_SEP_MID: i32 = 9;
    const ID_VIEW_LOGS: i32 = 10;
    const ID_AUTOSTART: i32 = 11;
    const ID_RESTART: i32 = 12;
    const ID_STOP: i32 = 13;

    #[derive(Clone)]
    enum TrayAction {
        ToggleWeb,
        OpenWebUi,
        CopyPin,
        ResetPin,
        OpenFolder,
        ViewLogs,
        ToggleAutostart,
        RestartService,
        StopService,
    }

    #[derive(Clone)]
    struct MenuItemSpec {
        id: i32,
        is_separator: bool,
        label: String,
        enabled: bool,
        toggle_checked: Option<bool>,
    }

    struct TrayShared {
        icon_name: String,
        title: String,
        icons_dir: String,
        revision: u32,
        is_active: bool,
        web_enabled: bool,
        pin: String,
        require_pin: bool,
        autostart_enabled: bool,
        menu_items: Vec<MenuItemSpec>,
    }

    impl TrayShared {
        fn new(icons_dir: String, web_enabled: bool, require_pin: bool, pin: String) -> Self {
            let mut s = Self {
                icon_name: "uzilibrary".to_string(),
                title: "UziLibrary: Idle".to_string(),
                icons_dir,
                revision: 1,
                is_active: false,
                web_enabled,
                pin,
                require_pin,
                autostart_enabled: is_linux_autostart_enabled(),
                menu_items: Vec::new(),
            };
            s.rebuild_menu();
            s
        }

        fn rebuild_menu(&mut self) {
            let status_line = if !self.web_enabled {
                "    ⏸️ Status: Web UI Off"
            } else if self.is_active {
                "    ⚡ Status: Online (Active)"
            } else {
                "    🟢 Status: Online (Idle)"
            };
            let mut items = vec![
                MenuItemSpec {
                    id: ID_HEADER,
                    is_separator: false,
                    label: "📖 UziLibrary - Personal Library".into(),
                    enabled: false,
                    toggle_checked: None,
                },
                MenuItemSpec {
                    id: ID_STATUS,
                    is_separator: false,
                    label: status_line.into(),
                    enabled: false,
                    toggle_checked: None,
                },
                MenuItemSpec {
                    id: ID_SEP_TOP,
                    is_separator: true,
                    label: String::new(),
                    enabled: true,
                    toggle_checked: None,
                },
                MenuItemSpec {
                    id: ID_OPEN_FOLDER,
                    is_separator: false,
                    label: "📁 Open Books Folder".into(),
                    enabled: true,
                    toggle_checked: None,
                },
                MenuItemSpec {
                    id: ID_SEP_WEB,
                    is_separator: true,
                    label: String::new(),
                    enabled: true,
                    toggle_checked: None,
                },
                MenuItemSpec {
                    id: ID_TOGGLE_WEB,
                    is_separator: false,
                    label: "🌐 Web Interface".into(),
                    enabled: true,
                    toggle_checked: Some(self.web_enabled),
                },
            ];

            if self.web_enabled {
                items.push(MenuItemSpec {
                    id: ID_OPEN_WEB,
                    is_separator: false,
                    label: "↗️ Open UziLibrary Web".into(),
                    enabled: true,
                    toggle_checked: None,
                });
                if self.require_pin && !self.pin.is_empty() {
                    items.push(MenuItemSpec {
                        id: ID_PAIR_PIN,
                        is_separator: false,
                        label: format!("🔑 Pairing PIN: {} (Copy)", self.pin),
                        enabled: true,
                        toggle_checked: None,
                    });
                    items.push(MenuItemSpec {
                        id: ID_RESET_PIN,
                        is_separator: false,
                        label: "♻️ Reset Pairing PIN".into(),
                        enabled: true,
                        toggle_checked: None,
                    });
                }
            }

            items.extend([
                MenuItemSpec {
                    id: ID_SEP_MID,
                    is_separator: true,
                    label: String::new(),
                    enabled: true,
                    toggle_checked: None,
                },
                MenuItemSpec {
                    id: ID_VIEW_LOGS,
                    is_separator: false,
                    label: "📋 View Live Logs (Terminal)".into(),
                    enabled: true,
                    toggle_checked: None,
                },
                MenuItemSpec {
                    id: ID_AUTOSTART,
                    is_separator: false,
                    label: "🚀 Start with Linux".into(),
                    enabled: true,
                    toggle_checked: Some(self.autostart_enabled),
                },
                MenuItemSpec {
                    id: ID_RESTART,
                    is_separator: false,
                    label: "🔄 Restart Service".into(),
                    enabled: true,
                    toggle_checked: None,
                },
                MenuItemSpec {
                    id: ID_STOP,
                    is_separator: false,
                    label: "⏹️ Stop Service".into(),
                    enabled: true,
                    toggle_checked: None,
                },
            ]);

            self.menu_items = items;
        }
    }

    fn item_props_map(spec: &MenuItemSpec) -> HashMap<String, OwnedValue> {
        let mut map = HashMap::new();
        if spec.is_separator {
            map.insert(
                "type".to_string(),
                OwnedValue::from(zbus::zvariant::Str::from("separator")),
            );
            map.insert(
                "label".to_string(),
                OwnedValue::from(zbus::zvariant::Str::from("")),
            );
            map.insert("visible".to_string(), OwnedValue::from(true));
        } else {
            map.insert(
                "type".to_string(),
                OwnedValue::from(zbus::zvariant::Str::from("standard")),
            );
            map.insert(
                "label".to_string(),
                OwnedValue::from(zbus::zvariant::Str::from(spec.label.clone())),
            );
            map.insert("enabled".to_string(), OwnedValue::from(spec.enabled));
            map.insert("visible".to_string(), OwnedValue::from(true));
            if let Some(checked) = spec.toggle_checked {
                map.insert(
                    "toggle-type".to_string(),
                    OwnedValue::from(zbus::zvariant::Str::from("checkmark")),
                );
                map.insert(
                    "toggle-state".to_string(),
                    OwnedValue::from(if checked { 1i32 } else { 0i32 }),
                );
            }
        }
        map
    }

    fn item_node_as_variant(spec: &MenuItemSpec) -> OwnedValue {
        let props = item_props_map(spec);
        let empty_children: Vec<OwnedValue> = Vec::new();
        let structure = StructureBuilder::new()
            .add_field(spec.id)
            .add_field(props)
            .add_field(empty_children)
            .build()
            .expect("valid dbusmenu item struct");
        OwnedValue::try_from(Value::Structure(structure)).expect("valid OwnedValue")
    }

    struct StatusNotifierItem {
        shared: Arc<StdMutex<TrayShared>>,
        action_tx: mpsc::UnboundedSender<TrayAction>,
    }

    #[interface(name = "org.kde.StatusNotifierItem")]
    impl StatusNotifierItem {
        #[zbus(property)]
        fn category(&self) -> &'static str {
            "ApplicationStatus"
        }

        #[zbus(property)]
        fn id(&self) -> &'static str {
            "uzilibrary"
        }

        #[zbus(property)]
        fn title(&self) -> String {
            self.shared.lock().unwrap().title.clone()
        }

        #[zbus(property)]
        fn status(&self) -> &'static str {
            "Active"
        }

        #[zbus(property)]
        fn icon_name(&self) -> String {
            self.shared.lock().unwrap().icon_name.clone()
        }

        #[zbus(property)]
        fn icon_theme_path(&self) -> String {
            self.shared.lock().unwrap().icons_dir.clone()
        }

        #[zbus(property)]
        fn menu(&self) -> OwnedObjectPath {
            OwnedObjectPath::try_from("/MenuBar").expect("valid object path")
        }

        #[zbus(property)]
        fn item_is_menu(&self) -> bool {
            false
        }

        fn activate(&self, _x: i32, _y: i32) {
            if self.shared.lock().unwrap().web_enabled {
                let _ = self.action_tx.send(TrayAction::OpenWebUi);
            }
        }

        fn secondary_activate(&self, _x: i32, _y: i32) {}

        fn scroll(&self, _delta: i32, _orientation: &str) {}

        #[zbus(signal)]
        async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

        #[zbus(signal)]
        async fn new_title(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

        #[zbus(signal)]
        async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
    }

    struct DBusMenu {
        shared: Arc<StdMutex<TrayShared>>,
        action_tx: mpsc::UnboundedSender<TrayAction>,
    }

    type DBusMenuLayout = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));

    #[interface(name = "com.canonical.dbusmenu")]
    impl DBusMenu {
        #[zbus(property)]
        fn version(&self) -> u32 {
            3
        }

        #[zbus(property)]
        fn text_direction(&self) -> &'static str {
            "ltr"
        }

        #[zbus(property)]
        fn status(&self) -> &'static str {
            "normal"
        }

        #[zbus(property)]
        fn icon_theme_path(&self) -> Vec<String> {
            vec![self.shared.lock().unwrap().icons_dir.clone()]
        }

        fn get_layout(
            &self,
            parent_id: i32,
            _recursion_depth: i32,
            _property_names: Vec<String>,
        ) -> DBusMenuLayout {
            let guard = self.shared.lock().unwrap();
            let rev = guard.revision;

            if parent_id != 0 {
                let props = guard
                    .menu_items
                    .iter()
                    .find(|m| m.id == parent_id)
                    .map(item_props_map)
                    .unwrap_or_default();
                return (rev, (parent_id, props, Vec::new()));
            }

            let children: Vec<OwnedValue> =
                guard.menu_items.iter().map(item_node_as_variant).collect();
            let mut root_props = HashMap::new();
            root_props.insert(
                "children-display".to_string(),
                OwnedValue::from(zbus::zvariant::Str::from("submenu")),
            );
            (rev, (0, root_props, children))
        }

        fn get_group_properties(
            &self,
            ids: Vec<i32>,
            property_names: Vec<String>,
        ) -> Vec<(i32, HashMap<String, OwnedValue>)> {
            let guard = self.shared.lock().unwrap();
            let filter = !property_names.is_empty();
            let mut result = Vec::new();
            for id in ids {
                if let Some(spec) = guard.menu_items.iter().find(|m| m.id == id) {
                    let mut props = item_props_map(spec);
                    if filter {
                        props.retain(|k, _| property_names.iter().any(|p| p == k));
                    }
                    result.push((id, props));
                }
            }
            result
        }

        fn get_property(&self, id: i32, name: String) -> OwnedValue {
            let guard = self.shared.lock().unwrap();
            if let Some(spec) = guard.menu_items.iter().find(|m| m.id == id) {
                let mut props = item_props_map(spec);
                if let Some(val) = props.remove(&name) {
                    return val;
                }
            }
            OwnedValue::from(zbus::zvariant::Str::from(""))
        }

        fn about_to_show(&self, id: i32) -> bool {
            if id == 0 {
                let live = is_linux_autostart_enabled();
                let mut guard = self.shared.lock().unwrap();
                if guard.autostart_enabled != live {
                    guard.autostart_enabled = live;
                    guard.revision = guard.revision.wrapping_add(1).max(1);
                    guard.rebuild_menu();
                    return true;
                }
            }
            false
        }

        fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
            if event_id == "clicked" {
                let action = match id {
                    ID_TOGGLE_WEB => Some(TrayAction::ToggleWeb),
                    ID_OPEN_WEB => Some(TrayAction::OpenWebUi),
                    ID_PAIR_PIN => Some(TrayAction::CopyPin),
                    ID_RESET_PIN => Some(TrayAction::ResetPin),
                    ID_OPEN_FOLDER => Some(TrayAction::OpenFolder),
                    ID_VIEW_LOGS => Some(TrayAction::ViewLogs),
                    ID_AUTOSTART => Some(TrayAction::ToggleAutostart),
                    ID_RESTART => Some(TrayAction::RestartService),
                    ID_STOP => Some(TrayAction::StopService),
                    _ => None,
                };
                if let Some(act) = action {
                    let _ = self.action_tx.send(act);
                }
            }
        }

        #[zbus(signal)]
        async fn layout_updated(
            emitter: &SignalEmitter<'_>,
            revision: u32,
            parent: i32,
        ) -> zbus::Result<()>;
    }

    async fn register_tray(conn: &Connection) {
        for watcher in [
            "org.kde.StatusNotifierWatcher",
            "org.ayatana.StatusNotifierWatcher",
        ] {
            let res = conn
                .call_method(
                    Some(watcher),
                    "/StatusNotifierWatcher",
                    Some(watcher),
                    "RegisterStatusNotifierItem",
                    &("/StatusNotifierItem",),
                )
                .await;
            if res.is_ok() {
                info!("Registered UziLibrary tray with {}", watcher);
                return;
            }
        }
        debug!("StatusNotifierWatcher not found; relying on AppIndicator bus discovery.");
    }

    fn open_url_or_path(target: &str) {
        if Command::new("xdg-open")
            .arg(target)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
        {
            return;
        }
        let _ = Command::new("gio")
            .args(["open", target])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    fn notify_desktop(title: &str, body: &str) {
        let _ = Command::new("notify-send")
            .args(["-a", "UziLibrary", "-i", "uzilibrary", title, body])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    fn is_linux_autostart_enabled() -> bool {
        Command::new("systemctl")
            .args(["--user", "is-enabled", "uzilibrary.service"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    fn set_linux_autostart(enable: bool) -> bool {
        let action = if enable { "enable" } else { "disable" };
        let _ = Command::new("systemctl")
            .args(["--user", action, "uzilibrary.service"])
            .status();
        is_linux_autostart_enabled()
    }

    fn copy_to_clipboard(text: &str) -> bool {
        let candidates: &[(&str, &[&str])] = &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ];
        for (bin, args) in candidates {
            if let Ok(mut child) = Command::new(bin)
                .args(*args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                if let Some(mut stdin) = child.stdin.take() {
                    if stdin.write_all(text.as_bytes()).is_ok() {
                        drop(stdin);
                        if child.wait().map(|s| s.success()).unwrap_or(false) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    fn open_terminal_logs() {
        let args = ["journalctl", "--user", "-u", "uzilibrary.service", "-f"];
        for term in ["ptyxis", "gnome-terminal", "konsole", "xterm", "alacritty", "kitty"] {
            let mut cmd = Command::new(term);
            if term == "ptyxis" || term == "gnome-terminal" {
                cmd.arg("--").args(args);
            } else {
                cmd.args(["-e", &args.join(" ")]);
            }
            if cmd
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
            {
                return;
            }
        }
        let _ = Command::new("journalctl").args(args).spawn();
    }

    fn web_url(tls_enabled: bool, port: u16) -> String {
        let scheme = if tls_enabled { "https" } else { "http" };
        let host = detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
        format!("{scheme}://{host}:{port}")
    }

    pub async fn run_tray(
        state: AppState,
        port: u16,
        web_cmd_tx: mpsc::UnboundedSender<bool>,
        web_state_rx: watch::Receiver<bool>,
    ) {
        if let Ok(v) = std::env::var("ENABLE_TRAY_ICON")
            && matches!(v.to_lowercase().as_str(), "0" | "false" | "no")
        {
            info!("System tray disabled via ENABLE_TRAY_ICON.");
            return;
        }
        if std::env::var("DBUS_SESSION_BUS_ADDRESS").is_err()
            && std::env::var("DISPLAY").is_err()
            && std::env::var("WAYLAND_DISPLAY").is_err()
        {
            info!("No graphical session detected; skipping system tray.");
            return;
        }

        let conn = match Connection::session().await {
            Ok(c) => c,
            Err(e) => {
                warn!("Could not connect to D-Bus session bus for tray: {e}");
                return;
            }
        };

        let icons_dir = state
            .project_root
            .join("icons")
            .to_string_lossy()
            .into_owned();
        let initial_pin = if state.require_pin {
            state.auth.pin()
        } else {
            String::new()
        };
        let initial_web_enabled = *web_state_rx.borrow();
        let shared = Arc::new(StdMutex::new(TrayShared::new(
            icons_dir,
            initial_web_enabled,
            state.require_pin,
            initial_pin,
        )));
        let (action_tx, mut action_rx) = mpsc::unbounded_channel::<TrayAction>();

        let menu = DBusMenu {
            shared: shared.clone(),
            action_tx: action_tx.clone(),
        };
        let sni = StatusNotifierItem {
            shared: shared.clone(),
            action_tx: action_tx.clone(),
        };

        if let Err(e) = conn.object_server().at("/MenuBar", menu).await {
            warn!("Failed exporting /MenuBar: {e}");
            return;
        }
        if let Err(e) = conn.object_server().at("/StatusNotifierItem", sni).await {
            warn!("Failed exporting /StatusNotifierItem: {e}");
            return;
        }

        let bus_name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        if let Err(e) = conn.request_name(bus_name.as_str()).await {
            warn!("Failed requesting D-Bus name {bus_name}: {e}");
            return;
        }

        register_tray(&conn).await;
        info!("UziLibrary Linux system tray started.");

        // Re-register if StatusNotifierWatcher restarts (e.g., GNOME Shell restart/unlock)
        let watcher_conn = conn.clone();
        tokio::spawn(async move {
            if let Ok(dbus_proxy) = zbus::fdo::DBusProxy::new(&watcher_conn).await
                && let Ok(mut stream) = dbus_proxy.receive_name_owner_changed().await
            {
                while let Some(sig) = stream.next().await {
                    if let Ok(args) = sig.args() {
                        let name = args.name().as_str();
                        let new_owner = args.new_owner().as_ref().map(|o| o.as_str()).unwrap_or("");
                        if !new_owner.is_empty()
                            && (name == "org.kde.StatusNotifierWatcher"
                                || name == "org.ayatana.StatusNotifierWatcher")
                        {
                            info!("Detected {} startup; re-registering tray icon.", name);
                            register_tray(&watcher_conn).await;
                        }
                    }
                }
            }
        });

        // Handle user menu clicks
        let act_state = state.clone();
        let act_shared = shared.clone();
        tokio::spawn(async move {
            while let Some(action) = action_rx.recv().await {
                match action {
                    TrayAction::ToggleWeb => {
                        let target = !act_shared.lock().unwrap().web_enabled;
                        let _ = web_cmd_tx.send(target);
                    }
                    TrayAction::OpenWebUi => {
                        open_url_or_path(&web_url(act_state.tls_enabled, port));
                    }
                    TrayAction::CopyPin => {
                        let pin = act_shared.lock().unwrap().pin.clone();
                        if !pin.is_empty() && copy_to_clipboard(&pin) {
                            info!("Copied UziLibrary Pairing PIN to clipboard");
                            notify_desktop(
                                "UziLibrary Pairing PIN",
                                &format!("PIN {pin} copied to clipboard"),
                            );
                        }
                    }
                    TrayAction::ResetPin => match act_state.auth.rotate() {
                        Ok(new_pin) => {
                            info!("Rotated UziLibrary pairing PIN via tray.");
                            notify_desktop(
                                "UziLibrary: Novo PIN",
                                &format!(
                                    "🔑 Novo PIN de pareamento: {new_pin}\nTodas as sessões anteriores foram encerradas."
                                ),
                            );
                            act_state.tray_notify.notify_one();
                        }
                        Err(e) => warn!("Failed rotating PIN: {e}"),
                    },
                    TrayAction::OpenFolder => {
                        let path = act_state.scanner.get_library_path();
                        if !path.is_empty() && std::path::Path::new(&path).exists() {
                            open_url_or_path(&path);
                        } else {
                            open_url_or_path(&web_url(act_state.tls_enabled, port));
                        }
                    }
                    TrayAction::ViewLogs => open_terminal_logs(),
                    TrayAction::ToggleAutostart => {
                        let target = !act_shared.lock().unwrap().autostart_enabled;
                        let _ = set_linux_autostart(target);
                        act_state.tray_notify.notify_one();
                    }
                    TrayAction::RestartService => {
                        let _ = Command::new("systemctl")
                            .args(["--user", "restart", "uzilibrary.service"])
                            .spawn();
                    }
                    TrayAction::StopService => {
                        let _ = Command::new("systemctl")
                            .args(["--user", "stop", "uzilibrary.service"])
                            .spawn();
                    }
                }
            }
        });

        // Event-driven active/idle loop: 0% CPU when idle!
        loop {
            let active = state.is_active(ACTIVITY_TIMEOUT_SECS);
            let current_pin = if state.require_pin {
                state.auth.pin()
            } else {
                String::new()
            };
            let current_autostart = is_linux_autostart_enabled();
            let current_web_enabled = *web_state_rx.borrow();

            let (icon_changed, new_rev) = {
                let mut guard = shared.lock().unwrap();
                let act_changed = guard.is_active != active;
                let pin_changed = guard.pin != current_pin;
                let auto_changed = guard.autostart_enabled != current_autostart;
                let web_changed = guard.web_enabled != current_web_enabled;
                if act_changed {
                    guard.is_active = active;
                    if active {
                        guard.icon_name = "uzilibrary-active".to_string();
                        guard.title = "UziLibrary: Active".to_string();
                    } else {
                        guard.icon_name = "uzilibrary".to_string();
                        guard.title = "UziLibrary: Idle".to_string();
                    }
                }
                if pin_changed {
                    guard.pin = current_pin;
                }
                if auto_changed {
                    guard.autostart_enabled = current_autostart;
                }
                if web_changed {
                    guard.web_enabled = current_web_enabled;
                }
                if act_changed || pin_changed || auto_changed || web_changed {
                    guard.revision = guard.revision.wrapping_add(1).max(1);
                    guard.rebuild_menu();
                    (act_changed, Some(guard.revision))
                } else {
                    (false, None)
                }
            };

            if icon_changed
                && let Ok(iface_ref) = conn
                    .object_server()
                    .interface::<_, StatusNotifierItem>("/StatusNotifierItem")
                    .await
            {
                let emitter = iface_ref.signal_emitter();
                let _ = StatusNotifierItem::new_icon(emitter).await;
                let _ = StatusNotifierItem::new_title(emitter).await;
            }

            if let Some(rev) = new_rev
                && let Ok(menu_ref) = conn
                    .object_server()
                    .interface::<_, DBusMenu>("/MenuBar")
                    .await
            {
                let _ = DBusMenu::layout_updated(menu_ref.signal_emitter(), rev, 0).await;
            }

            if active {
                let last = state.last_activity.load(Ordering::Relaxed);
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let elapsed = now.saturating_sub(last);
                let wait_secs = ACTIVITY_TIMEOUT_SECS.saturating_sub(elapsed).max(2);
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(wait_secs)) => {}
                    _ = state.tray_notify.notified() => {}
                }
            } else {
                state.tray_notify.notified().await;
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::run_tray;

#[cfg(not(target_os = "linux"))]
pub async fn run_tray(
    _state: crate::state::AppState,
    _port: u16,
    _web_cmd_tx: tokio::sync::mpsc::UnboundedSender<bool>,
    _web_state_rx: tokio::sync::watch::Receiver<bool>,
) {}
