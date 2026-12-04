#!/usr/bin/env bash
# Lives on the server at ~/projector-golf/receive.sh. It is the only command
# the GitHub deploy key may run (see deploy/README.md): it reads a build
# archive on stdin, swaps it in, restarts the game and checks it answers.
# If the new build doesn't come up, the previous one is put back.
set -euo pipefail
cd "$HOME/projector-golf"

rm -rf release.new
mkdir release.new
tar -xzf - -C release.new --no-same-owner
test -x release.new/golf-server
test -x release.new/run.sh
test -f release.new/dist/index.html

rm -rf release.old
if [ -d release ]; then mv release release.old; fi
mv release.new release

port=$(sed -n 's/^PORT=//p' .env)
healthy() {
  # The daemon restarts the server as soon as the old one exits.
  pkill -TERM -x golf-server || true
  for _ in $(seq 20); do
    sleep 0.5
    if curl -fsS "http://127.0.0.1:${port:-8080}/healthz" >/dev/null 2>&1; then
      return 0
    fi
  done
  return 1
}

if healthy; then
  echo "deployed"
  exit 0
fi
echo "new build did not start; putting the previous one back" >&2
if [ -d release.old ]; then
  rm -rf release.failed
  mv release release.failed
  mv release.old release
  healthy || echo "previous build is not answering either" >&2
fi
exit 1
