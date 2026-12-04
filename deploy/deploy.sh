#!/usr/bin/env bash
# Build and roll out the latest code. Run on the server, in the clone:
#   ~/projector-golf/deploy/deploy.sh
# The Forge daemon (deploy/run.sh) restarts the server on the new build.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

git pull --ff-only
cargo build --release --locked -p golf-server
./scripts/build-web.sh

# Swap the new build in whole, keeping the previous one for a quick rollback.
rm -rf release.new
mkdir release.new
cp target/release/golf-server release.new/
cp -r dist release.new/dist
rm -rf release.old
if [ -d release ]; then mv release release.old; fi
mv release.new release

# Stop the old server gently; the daemon starts the new one straight away.
pkill -TERM -x golf-server || true
echo "deployed"
