#!/bin/sh
# Serve the AgentLeash read-only dashboard. No build step, no dependencies.
# Usage: ./serve.sh [port]   (default 8000)
set -eu
cd "$(dirname "$0")"
PORT="${1:-8000}"
echo "AgentLeash dashboard: http://localhost:${PORT}/  (Ctrl-C to stop)"
exec python3 -m http.server "${PORT}"
