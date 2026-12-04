#!/usr/bin/env bash
# What the Forge daemon runs. Ships inside each build, in
# ~/projector-golf/release/. Settings come from ~/projector-golf/.env, which
# only exists on the server (see deploy/README.md).
set -euo pipefail
cd "$(dirname "$0")"
set -a
. ../.env
set +a
export GOLF_DIST="$PWD/dist"
exec ./golf-server
