#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(dirname "$SCRIPT_DIR")"
TARGET_LIB="$REPO_DIR/libs/libpdfium.so"

if [ -f "$TARGET_LIB" ]; then
    exit 0
fi

mkdir -p "$REPO_DIR/libs"

ARCH="$(uname -m)"
case "$ARCH" in
    x86_64|amd64)   PDFIUM_ARCH="x64" ;;
    aarch64|arm64)  PDFIUM_ARCH="arm64" ;;
    *)
        echo "Arquitetura nao suportada para download automatico do PDFium: $ARCH" >&2
        exit 1
        ;;
esac

URL="https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-linux-${PDFIUM_ARCH}.tgz"
TMP_TGZ="$(mktemp /tmp/pdfium-XXXXXX.tgz)"
trap 'rm -f "$TMP_TGZ"' EXIT

echo "Baixando libpdfium.so ($PDFIUM_ARCH) de bblanchon/pdfium-binaries..."
curl -fL --retry 3 -o "$TMP_TGZ" "$URL"
tar -xzf "$TMP_TGZ" -C "$REPO_DIR/libs" --strip-components=1 lib/libpdfium.so
echo "libpdfium.so instalada em $TARGET_LIB"
