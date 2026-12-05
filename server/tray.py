"""
Cross-platform system tray indicator for Uzi Library.
Supports native Linux desktop (StatusNotifierItem + DBusMenu) on GNOME/KDE/Wayland,
and falls back to pystray on Windows or environments without D-Bus.
"""

import os
import sys
import time
import logging
import threading
import subprocess
import webbrowser
from pathlib import Path
from typing import Optional, Callable

logger = logging.getLogger("uzi_library.tray")

PROJECT_ROOT = Path(__file__).resolve().parent.parent
ICONS_DIR = str(PROJECT_ROOT / "icons")
ICON_PNG = PROJECT_ROOT / "icons" / "uzi-library.png"
ICON_ICO = PROJECT_ROOT / "icons" / "uzi-library.ico"
ICON_ACTIVE = PROJECT_ROOT / "icons" / "uzi-library-active.png"

# Activity tracking (timeout: 2 minutes / 120 seconds)
_LAST_ACTIVITY_TIME = 0.0
ACTIVITY_TIMEOUT_SECONDS = 120.0


def record_activity():
    """Record an interaction/request with Uzi Library."""
    global _LAST_ACTIVITY_TIME
    _LAST_ACTIVITY_TIME = time.time()


def is_active(timeout: float = ACTIVITY_TIMEOUT_SECONDS) -> bool:
    """Return True if an activity happened within the timeout period."""
    global _LAST_ACTIVITY_TIME
    return (time.time() - _LAST_ACTIVITY_TIME) < timeout


# Check D-Bus availability (Linux native)
HAS_DBUS = False
if sys.platform.startswith("linux"):
    try:
        import dbus
        import dbus.service
        import dbus.mainloop.glib
        from gi.repository import GLib
        HAS_DBUS = True
    except ImportError as e:
        logger.debug("D-Bus or GLib not available: %s", e)

# Check pystray availability (Windows / fallback)
HAS_PYSTRAY = False
if sys.platform == "win32":
    try:
        import pystray
        from PIL import Image
        HAS_PYSTRAY = True
    except ImportError:
        pass


def open_web_ui(url: str = "http://localhost:8000"):
    """Open Uzi Library web application in default browser."""
    try:
        webbrowser.open(url)
    except Exception as e:
        logger.error("Failed to open web browser: %s", e)


def get_active_books_path() -> Optional[str]:
    """Retrieve path of active library folder from server configuration."""
    try:
        from server.config import ConfigManager
        cfg = ConfigManager()
        active = cfg.get_active_library()
        if active and active.get("path"):
            return active["path"]
        libs = cfg.get_libraries()
        if libs and libs[0].get("path"):
            return libs[0]["path"]
    except Exception as e:
        logger.debug("Could not determine books path: %s", e)
    return None


def open_library_folder():
    """Open active books folder in native file manager."""
    path = get_active_books_path()
    if not path or not os.path.exists(path):
        open_web_ui()
        return

    try:
        if sys.platform == "win32":
            os.startfile(path)
        elif sys.platform == "darwin":
            subprocess.Popen(["open", path])
        else:
            subprocess.Popen(["xdg-open", path])
    except Exception as e:
        logger.error("Failed to open library folder: %s", e)


def open_terminal_logs():
    """Launch terminal emulator following journalctl logs on Linux."""
    cmd = ["journalctl", "--user", "-u", "uzi-library.service", "-f"]
    for term in ["ptyxis", "gnome-terminal", "konsole", "xterm", "alacritty", "kitty"]:
        if subprocess.run(["which", term], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
            if term in ("ptyxis", "gnome-terminal"):
                subprocess.Popen([term, "--"] + cmd)
            else:
                subprocess.Popen([term, "-e", " ".join(cmd)])
            return
    # Fallback to direct execution
    subprocess.Popen(cmd)


def restart_service():
    """Restart background service."""
    if sys.platform.startswith("linux"):
        subprocess.Popen(["systemctl", "--user", "restart", "uzi-library.service"])


def stop_service():
    """Stop background service."""
    if sys.platform.startswith("linux"):
        subprocess.Popen(["systemctl", "--user", "stop", "uzi-library.service"])
    else:
        sys.exit(0)


# =========================================================================
# Linux D-Bus StatusNotifierItem Implementation
# =========================================================================
if HAS_DBUS:

    class StatusNotifierItem(dbus.service.Object):
        """Implements org.kde.StatusNotifierItem D-Bus interface."""

        def __init__(self, bus: dbus.Bus, object_path: str, menu_path: str):
            super().__init__(bus, object_path)
            self.menu_path = menu_path
            self.icon_name = "uzi-library"
            self.title = "Uzi Library: Idle"
            self.status = "Active"

        @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")
        def Get(self, interface: str, prop: str):
            if prop == "Category":
                return "ApplicationStatus"
            elif prop == "Id":
                return "uzi-library"
            elif prop == "Title":
                return self.title
            elif prop == "Status":
                return self.status
            elif prop == "IconName":
                return self.icon_name
            elif prop == "IconThemePath":
                return ICONS_DIR
            elif prop == "Menu":
                return dbus.ObjectPath(self.menu_path)
            elif prop == "ItemIsMenu":
                return False
            return ""

        @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="s", out_signature="a{sv}")
        def GetAll(self, interface: str):
            return {
                "Category": "ApplicationStatus",
                "Id": "uzi-library",
                "Title": self.title,
                "Status": self.status,
                "IconName": self.icon_name,
                "IconThemePath": ICONS_DIR,
                "Menu": dbus.ObjectPath(self.menu_path),
                "ItemIsMenu": False,
            }

        @dbus.service.signal("org.kde.StatusNotifierItem")
        def NewIcon(self):
            pass

        @dbus.service.signal("org.kde.StatusNotifierItem")
        def NewStatus(self, status: str):
            pass

        @dbus.service.signal("org.kde.StatusNotifierItem")
        def NewTitle(self):
            pass

        @dbus.service.method("org.kde.StatusNotifierItem", in_signature="ii", out_signature="")
        def Activate(self, x: int = 0, y: int = 0):
            # Left click: open Web UI in browser
            open_web_ui()

        @dbus.service.method("org.kde.StatusNotifierItem", in_signature="ii", out_signature="")
        def SecondaryActivate(self, x: int = 0, y: int = 0):
            pass

        @dbus.service.method("org.kde.StatusNotifierItem", in_signature="is", out_signature="")
        def Scroll(self, delta: int, orientation: str):
            pass

        def update_icon(self, icon_name: str, title: str):
            changed = False
            if self.icon_name != icon_name:
                self.icon_name = icon_name
                self.NewIcon()
                changed = True
            if self.title != title:
                self.title = title
                self.NewTitle()
                changed = True
            return changed


    class DBusMenu(dbus.service.Object):
        """Implements com.canonical.dbusmenu D-Bus interface for top-panel dropdown."""

        # Fixed, non-overlapping item IDs so GNOME AppIndicator never reuses a
        # separator widget for a clickable item if optional rows are ever added.
        ID_HEADER = 1
        ID_HOST = 2
        ID_SEP_TOP = 3
        ID_OPEN_WEB = 4
        ID_OPEN_FOLDER = 5
        ID_SEP_MID = 6
        ID_VIEW_LOGS = 7
        ID_RESTART = 8
        ID_STOP = 9

        def __init__(self, bus: dbus.Bus, object_path: str, app: "LinuxTrayApp"):
            super().__init__(bus, object_path)
            self.app = app
            self.revision = 1
            self.callbacks: dict[int, Callable[[], None]] = {
                self.ID_OPEN_WEB: lambda: open_web_ui(f"http://localhost:{self.app.port}"),
                self.ID_OPEN_FOLDER: open_library_folder,
                self.ID_VIEW_LOGS: open_terminal_logs,
                self.ID_RESTART: restart_service,
                self.ID_STOP: stop_service,
            }

        def _make_item_props(self, label: str, enabled: bool = True) -> dbus.Dictionary:
            return dbus.Dictionary({
                "type": dbus.String("standard", variant_level=1),
                "label": dbus.String(label, variant_level=1),
                "enabled": dbus.Boolean(enabled, variant_level=1),
                "visible": dbus.Boolean(True, variant_level=1),
            }, signature="sv")

        def _make_separator_props(self) -> dbus.Dictionary:
            return dbus.Dictionary({
                "type": dbus.String("separator", variant_level=1),
                "label": dbus.String("", variant_level=1),
                "visible": dbus.Boolean(True, variant_level=1),
            }, signature="sv")

        def _build_menu_items(self) -> list[tuple[int, dbus.Dictionary]]:
            active = is_active(ACTIVITY_TIMEOUT_SECONDS)
            status_text = "Active" if active else "Idle"
            status_bullet = "🟢" if active else "⚪"

            return [
                (self.ID_HEADER, self._make_item_props(f"📖 Uzi Library ({status_text})", enabled=False)),
                (self.ID_HOST, self._make_item_props(f"    {status_bullet} http://localhost:{self.app.port}", enabled=False)),
                (self.ID_SEP_TOP, self._make_separator_props()),
                (self.ID_OPEN_WEB, self._make_item_props("🌐 Open Web UI (Browser)", enabled=True)),
                (self.ID_OPEN_FOLDER, self._make_item_props("📁 Open Books Folder", enabled=True)),
                (self.ID_SEP_MID, self._make_separator_props()),
                (self.ID_VIEW_LOGS, self._make_item_props("📋 View Live Logs (Terminal)", enabled=True)),
                (self.ID_RESTART, self._make_item_props("🔄 Restart Library Service", enabled=True)),
                (self.ID_STOP, self._make_item_props("⏹️ Stop Library Service", enabled=True)),
            ]

        @dbus.service.method("com.canonical.dbusmenu", in_signature="iias", out_signature="u(ia{sv}av)")
        def GetLayout(self, parent_id: int, recursion_depth: int, property_names: list):
            empty_children = dbus.Array([], signature="v")
            menu_items = self._build_menu_items()

            if int(parent_id) != 0:
                items_by_id = dict(menu_items)
                props = items_by_id.get(int(parent_id), dbus.Dictionary({}, signature="sv"))
                return (dbus.UInt32(self.revision), (dbus.Int32(parent_id), props, empty_children))

            children = [
                (dbus.Int32(item_id), props, empty_children)
                for item_id, props in menu_items
            ]
            root_props = dbus.Dictionary({
                "children-display": dbus.String("submenu", variant_level=1),
            }, signature="sv")
            root = (dbus.Int32(0), root_props, dbus.Array(children, signature="(ia{sv}av)"))
            return (dbus.UInt32(self.revision), root)

        @dbus.service.method("com.canonical.dbusmenu", in_signature="aias", out_signature="a(ia{sv})")
        def GetGroupProperties(self, ids: list, property_names: list):
            items_by_id = dict(self._build_menu_items())
            wanted_props = set(str(p) for p in property_names) if property_names else None
            result = []
            for raw_id in ids:
                item_id = int(raw_id)
                props = items_by_id.get(item_id)
                if props is None:
                    continue
                if wanted_props is not None:
                    filtered = dbus.Dictionary(
                        {k: v for k, v in props.items() if str(k) in wanted_props},
                        signature="sv",
                    )
                else:
                    filtered = props
                result.append((dbus.Int32(item_id), filtered))
            return dbus.Array(result, signature="(ia{sv})")

        @dbus.service.method("com.canonical.dbusmenu", in_signature="is", out_signature="v")
        def GetProperty(self, id: int, name: str):
            items_by_id = dict(self._build_menu_items())
            props = items_by_id.get(int(id))
            if props and str(name) in props:
                return props[str(name)]
            return dbus.String("")

        @dbus.service.method("com.canonical.dbusmenu", in_signature="i", out_signature="b")
        def AboutToShow(self, id: int):
            return dbus.Boolean(False)

        @dbus.service.method("com.canonical.dbusmenu", in_signature="isvu", out_signature="")
        def Event(self, id: int, event_id: str, data: str, timestamp: int):
            if event_id == "clicked":
                cb = self.callbacks.get(int(id))
                if cb:
                    cb()

        @dbus.service.signal("com.canonical.dbusmenu", signature="ui")
        def LayoutUpdated(self, revision: int, parent: int):
            pass

        def notify_update(self):
            self.revision += 1
            self.LayoutUpdated(self.revision, 0)


    class LinuxTrayApp:
        """Controller for the Linux StatusNotifierItem system tray."""

        def __init__(self, port: int = 8000):
            self.port = port
            self.loop: Optional[GLib.MainLoop] = None
            dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
            self.bus = dbus.SessionBus()

            self.menu = DBusMenu(self.bus, "/MenuBar", self)
            self.sni = StatusNotifierItem(self.bus, "/StatusNotifierItem", "/MenuBar")

            pid = os.getpid()
            self.bus_name = dbus.service.BusName(
                f"org.kde.StatusNotifierItem-{pid}-1",
                self.bus,
            )

            self.is_active_state = False
            self.register_tray()

            # Poll every 2 seconds for active user requests
            GLib.timeout_add_seconds(2, self.periodic_check)

        def register_tray(self):
            for watcher_name in ["org.kde.StatusNotifierWatcher", "org.ayatana.StatusNotifierWatcher"]:
                try:
                    watcher = self.bus.get_object(watcher_name, "/StatusNotifierWatcher")
                    watcher.RegisterStatusNotifierItem("/StatusNotifierItem", dbus_interface=watcher_name)
                    logger.info("Registered Uzi Library tray with %s", watcher_name)
                    return
                except Exception:
                    pass
            logger.debug("StatusNotifierWatcher registration handled by AppIndicator bus scanner.")

        def periodic_check(self):
            self.refresh_state()
            return True

        def refresh_state(self):
            active = is_active(ACTIVITY_TIMEOUT_SECONDS)
            if active != self.is_active_state:
                self.is_active_state = active
                if active:
                    icon = "uzi-library-active"
                    title = "Uzi Library: Active"
                else:
                    icon = "uzi-library"
                    title = "Uzi Library: Idle"
                self.sni.update_icon(icon, title)
                self.menu.notify_update()

        def run(self):
            self.loop = GLib.MainLoop()
            self.loop.run()

        def stop(self):
            if self.loop and self.loop.is_running():
                self.loop.quit()


# =========================================================================
# Windows / Generic pystray Implementation
# =========================================================================
class WindowsTrayApp:
    """Controller for Windows system tray using pystray."""

    def __init__(self, port: int = 8000):
        self.port = port
        self.icon = None
        self.running = False
        self.is_active_state = False

    def _monitor_loop(self, icon_clean, icon_active):
        while self.running:
            time.sleep(2)
            active = is_active(ACTIVITY_TIMEOUT_SECONDS)
            if active != self.is_active_state:
                self.is_active_state = active
                if self.icon:
                    try:
                        self.icon.icon = icon_active if active else icon_clean
                        self.icon.title = f"Uzi Library: {'Active' if active else 'Idle'}"
                    except Exception as e:
                        logger.debug("Failed to update Windows tray icon: %s", e)

    def run(self):
        if not HAS_PYSTRAY:
            logger.warning("pystray not installed; skipping Windows system tray.")
            return

        icon_clean = None
        icon_active = None
        if ICON_ICO.exists():
            try:
                icon_clean = Image.open(str(ICON_ICO))
            except Exception:
                pass
        if not icon_clean and ICON_PNG.exists():
            try:
                icon_clean = Image.open(str(ICON_PNG))
            except Exception:
                pass

        if ICON_ACTIVE.exists():
            try:
                icon_active = Image.open(str(ICON_ACTIVE))
            except Exception:
                pass
        if not icon_active:
            icon_active = icon_clean

        if not icon_clean:
            logger.warning("No icon image found for tray.")
            return

        self.running = True
        monitor_thread = threading.Thread(target=self._monitor_loop, args=(icon_clean, icon_active), daemon=True)
        monitor_thread.start()

        menu = pystray.Menu(
            pystray.MenuItem("📖 Uzi Library", None, enabled=False),
            pystray.MenuItem(f"    Local: http://localhost:{self.port}", None, enabled=False),
            pystray.Menu.SEPARATOR,
            pystray.MenuItem("🌐 Open Web UI (Browser)", lambda: open_web_ui(f"http://localhost:{self.port}"), default=True),
            pystray.MenuItem("📁 Open Books Folder", open_library_folder),
            pystray.Menu.SEPARATOR,
            pystray.MenuItem("⏹️ Exit / Stop Service", self.stop),
        )

        self.icon = pystray.Icon("uzi-library", icon_clean, "Uzi Library: Idle", menu)
        self.icon.run()

    def stop(self):
        self.running = False
        if self.icon:
            self.icon.stop()


# =========================================================================
# Global Tray Management
# =========================================================================
_ACTIVE_TRAY = None


def start_tray_in_background(port: int = 8000) -> Optional[object]:
    """Initialize and start the system tray icon in a dedicated daemon thread."""
    global _ACTIVE_TRAY

    if os.environ.get("ENABLE_TRAY_ICON", "1").lower() in ("0", "false", "no"):
        logger.info("System tray disabled via ENABLE_TRAY_ICON environment variable.")
        return None

    # Linux native path
    if HAS_DBUS:
        if not os.environ.get("DBUS_SESSION_BUS_ADDRESS") and not os.environ.get("DISPLAY") and not os.environ.get("WAYLAND_DISPLAY"):
            logger.info("No graphical session detected; skipping system tray.")
            return None

        try:
            app = LinuxTrayApp(port=port)
            thread = threading.Thread(target=app.run, name="UziLibraryTray", daemon=True)
            thread.start()
            _ACTIVE_TRAY = app
            logger.info("Uzi Library Linux system tray started in background.")
            return app
        except Exception as e:
            logger.warning("Could not initialize Linux system tray: %s", e)

    # Windows pystray path
    elif sys.platform == "win32" and HAS_PYSTRAY:
        try:
            app = WindowsTrayApp(port=port)
            thread = threading.Thread(target=app.run, name="UziLibraryTrayWin", daemon=True)
            thread.start()
            _ACTIVE_TRAY = app
            logger.info("Uzi Library Windows system tray started in background.")
            return app
        except Exception as e:
            logger.warning("Could not initialize Windows system tray: %s", e)

    return None


def stop_tray():
    """Stop active tray icon if running."""
    global _ACTIVE_TRAY
    if _ACTIVE_TRAY and hasattr(_ACTIVE_TRAY, "stop"):
        try:
            _ACTIVE_TRAY.stop()
        except Exception:
            pass
        _ACTIVE_TRAY = None
