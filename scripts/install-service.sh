#!/usr/bin/env bash
set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(dirname "$SCRIPT_DIR")"
SYSTEMD_USER_DIR="$HOME/.config/systemd/user"

mkdir -p "$SYSTEMD_USER_DIR"

# Ensure libpdfium.so and Rust release binary exist
chmod +x "$SCRIPT_DIR/ensure-pdfium.sh"
"$SCRIPT_DIR/ensure-pdfium.sh"
if [ ! -x "$REPO_DIR/target/release/uzilibrary" ]; then
    echo "Compilando backend Rust (release)..."
    (cd "$REPO_DIR" && cargo build --release)
fi

mkdir -p "$HOME/.local/bin"
install -m 755 "$REPO_DIR/target/release/uzilibrary" "$HOME/.local/bin/uzilibrary"

# Clean up legacy services if they exist
for legacy_svc in book-library.service uzi-library.service; do
    if systemctl --user is-active --quiet "$legacy_svc" 2>/dev/null; then
        echo "Parando servico legado $legacy_svc..."
        systemctl --user stop "$legacy_svc"
    fi
    if systemctl --user is-enabled --quiet "$legacy_svc" 2>/dev/null; then
        echo "Desativando servico legado $legacy_svc..."
        systemctl --user disable "$legacy_svc"
    fi
    rm -f "$SYSTEMD_USER_DIR/$legacy_svc"
done

# Copy uzilibrary.service
cp "$SCRIPT_DIR/uzilibrary.service" "$SYSTEMD_USER_DIR/uzilibrary.service"

echo "Recarregando daemon do systemd user..."
systemctl --user daemon-reload

echo "Habilitando uzilibrary.service para iniciar com o computador..."
systemctl --user enable uzilibrary.service

echo "Iniciando uzilibrary.service..."
systemctl --user restart uzilibrary.service

echo "=========================================================="
echo "  Uzi Library configurada com sucesso para boot no Linux!"
echo "  Status:"
systemctl --user status uzilibrary.service --no-pager
echo "=========================================================="
