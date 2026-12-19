#!/usr/bin/env bash
set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

echo "========================================================"
echo "           Iniciando Uzi Library (Rust)"
echo "========================================================"
echo ""

# Ensure libpdfium.so exists
chmod +x "$SCRIPT_DIR/scripts/ensure-pdfium.sh"
"$SCRIPT_DIR/scripts/ensure-pdfium.sh"

# Ensure Rust release binary exists
BIN="$SCRIPT_DIR/target/release/uzilibrary"
if [ ! -x "$BIN" ]; then
    echo "Compilando backend Rust (release)..."
    cargo build --release
fi

# Ensure client production build exists
if [ ! -f "client/dist/index.html" ]; then
    echo "Compilando frontend para producao..."
    cd client
    if command -v bun &> /dev/null; then
        bun install && bun run build
    else
        npm install && npm run build
    fi
    cd ..
fi

# Detect LAN IP
LAN_IP=$(ip -4 route get 8.8.8.8 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i=="src") print $(i+1)}' | head -n1 || true)

echo "========================================================"
echo "              Uzi Library pronta!"
echo "  - Local [este PC]:            http://localhost:8000"
if [ -n "$LAN_IP" ]; then
    echo "  - Rede [outros dispositivos]: http://$LAN_IP:8000"
fi
echo "========================================================"
echo ""

# Open browser if DISPLAY/browser available
if command -v xdg-open &> /dev/null && [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
    xdg-open "http://localhost:8000" >/dev/null 2>&1 &
fi

exec "$BIN" --host 0.0.0.0 --port 8000
