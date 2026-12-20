#!/usr/bin/env bash
# Compatibility wrapper — delegates to the standardized scripts/install.sh.
exec "$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/install.sh" "$@"
