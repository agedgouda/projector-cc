#!/usr/bin/env bash
# What the Forge daemon runs. Settings come from .env next to this folder,
# which is never committed (see deploy/README.md).
set -euo pipefail
cd "$(dirname "$0")/.."
set -a
. ./.env
set +a
export GOLF_DIST="$PWD/release/dist"
exec ./release/golf-server
