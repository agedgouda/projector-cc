# Hosting at about.projecthq.app/golf

The game runs as its own small server on the Forge box, in `~/projector-golf`,
separate from the about.projecthq.app site. nginx sends `/golf/` to it; the
rest of the site is unchanged.

## One-time setup (as `forge`, over SSH)

1. Tools:
   ```
   sudo apt install -y brotli
   curl --proto '=https' -sSf https://sh.rustup.rs | sh -s -- -y
   ~/.cargo/bin/rustup target add wasm32-unknown-unknown
   ```
   With 1 GB of memory, add swap first; the build needs about 1.5 GB.
2. Code: `git clone <repo URL> ~/projector-golf`
3. Settings, readable only by `forge`:
   ```
   cd ~/projector-golf
   umask 077
   printf 'GOLF_TOKEN_KEY=%s\nPUBLIC_URL=https://about.projecthq.app/golf\nPORT=8090\n' \
     "$(openssl rand -base64 48)" > .env
   ```
   Keep the key private and never commit it. Changing it later breaks every
   challenge link already shared.
4. First build: `~/projector-golf/deploy/deploy.sh`
5. Forge > server > Daemons > new daemon:
   - Command: `/home/forge/projector-golf/deploy/run.sh`
   - User: `forge`
   - Directory: `/home/forge/projector-golf`
6. Forge > about.projecthq.app > Edit Nginx Configuration: paste
   `nginx-golf.conf` where it says.
7. Check: `https://about.projecthq.app/golf/healthz` says `ok`.

## Updating

Push to the repo, then on the server: `~/projector-golf/deploy/deploy.sh`

Rollback: `mv release release.bad && mv release.old release && pkill -x golf-server`
