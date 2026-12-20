#!/usr/bin/env bash
# One-time setup / upgrade script for UziLibrary (Rust + HTTPS + PIN + Tray).
set -euo pipefail

PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SYSTEMD_USER_DIR="$HOME/.config/systemd/user"

echo "=== 1. Checking libpdfium.so ==="
chmod +x "${PROJECT_ROOT}/scripts/ensure-pdfium.sh"
"${PROJECT_ROOT}/scripts/ensure-pdfium.sh"

echo "=== 2. Building UziLibrary Rust release binary ==="
(cd "${PROJECT_ROOT}" && cargo build --release)

if command -v npm >/dev/null 2>&1 && [[ -f "${PROJECT_ROOT}/client/package.json" ]]; then
  echo "=== 3. Building Web UI frontend ==="
  (cd "${PROJECT_ROOT}/client" && npm run build)
fi

echo "=== 4. Installing CLI/server binary to ~/.local/bin/uzilibrary ==="
mkdir -p "$HOME/.local/bin"
install -m 0755 "${PROJECT_ROOT}/target/release/uzilibrary" "$HOME/.local/bin/uzilibrary"

echo "=== 5. Installing and restarting uzilibrary.service ==="
mkdir -p "$SYSTEMD_USER_DIR"
for legacy_svc in book-library.service uzi-library.service; do
  if systemctl --user is-active --quiet "$legacy_svc" 2>/dev/null; then
    systemctl --user stop "$legacy_svc"
  fi
  if systemctl --user is-enabled --quiet "$legacy_svc" 2>/dev/null; then
    systemctl --user disable "$legacy_svc"
  fi
  rm -f "$SYSTEMD_USER_DIR/$legacy_svc"
done

cp "${PROJECT_ROOT}/uzilibrary.service" "$SYSTEMD_USER_DIR/uzilibrary.service"
systemctl --user daemon-reload
systemctl --user enable --now uzilibrary.service
systemctl --user restart uzilibrary.service

echo ""
echo "=== UziLibrary installation complete! ==="
"$HOME/.local/bin/uzilibrary" pin
