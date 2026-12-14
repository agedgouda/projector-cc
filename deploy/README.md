# Hosting at project-console.com/golf

GitHub builds the game on every push to `master` and sends it to the Forge
server, which only runs it. The game lives in `~/projector-golf`, separate
from the project-console.com site; nginx sends `/golf/` to it and the rest of
the site is unchanged.

```
~/projector-golf/
  .env          settings and signing key (made once, on the server only)
  receive.sh    takes a build from GitHub (copied once from deploy/)
  release/      the running build: golf-server, run.sh, dist/
  release.old/  the build before it, for rollback
```

## One-time setup

### 1. Server folder and settings (SSH in as `forge`)

```
mkdir -p ~/projector-golf && cd ~/projector-golf
umask 077
printf 'GOLF_TOKEN_KEY=%s\nPUBLIC_URL=https://project-console.com/golf\nPORT=8090\n' \
  "$(openssl rand -base64 48)" > .env
```

Keep the key private and never commit it. Changing it later breaks every
challenge link already shared. If something on the server already uses
port 8090, pick another and use it in `nginx-golf.conf` too.

Copy the receiver up from your Mac:

```
scp deploy/receive.sh forge@SERVER:projector-golf/receive.sh
ssh forge@SERVER chmod 700 projector-golf/receive.sh
```

### 2. Deploy key (on your Mac)

A key used only by GitHub, that can only run `receive.sh`:

```
ssh-keygen -t ed25519 -N '' -C github-deploy-golf -f /tmp/golf_deploy
```

On the server, add one line to `~/.ssh/authorized_keys`: the text below, a
space, then the contents of `/tmp/golf_deploy.pub`.

```
command="/home/forge/projector-golf/receive.sh",restrict
```

Add it by hand rather than through Forge's SSH Keys page, which can't add
the `command=` limit.

### 3. GitHub secrets

Repo > Settings > Secrets and variables > Actions > New repository secret:

- `DEPLOY_HOST`: the server's IP address
- `DEPLOY_SSH_KEY`: the contents of `/tmp/golf_deploy` (the private half)
- `DEPLOY_KNOWN_HOSTS`: the output of `ssh-keyscan -t ed25519 SERVER_IP`

Then delete both `/tmp/golf_deploy` files from your Mac.

### 4. First deploy

Push to `master` (or Actions > Deploy > Run workflow). This first run ends
with "new build did not start", because nothing runs it yet; the build is in
place.

### 5. Forge daemon

Forge > server > Daemons > new daemon:

- Command: `/home/forge/projector-golf/release/run.sh`
- User: `forge`
- Directory: `/home/forge/projector-golf`

### 6. nginx

Forge > project-console.com > Edit Nginx Configuration: paste
`nginx-golf.conf` where it says.

### 7. Check

`https://project-console.com/golf/healthz` says `ok`. Re-run the workflow
once; it should end with "deployed".

## Updating

Push to `master`. If a build fails its tests or doesn't start, the server
keeps running the previous one.

Live two-player games are held in the server's memory, so a deploy ends any
being played; their players see "That game has ended". Challenge links are
unaffected.

Manual rollback, on the server:

```
cd ~/projector-golf && mv release release.bad && mv release.old release && pkill -x golf-server
```
