# Running atelierd

## On a VPS (one command)

On a Linux box that already has Tailscale (`tailscale up` as yourself, not with a tagged key):

```
curl -fsSL https://raw.githubusercontent.com/evdc/atelier/main/scripts/install-server.sh | sudo sh
```

It installs the release binary for your CPU, creates an `atelier` user, installs Claude Code for it, writes a systemd
unit that listens on loopback and the tailnet address only, and prints what is left to do. Re-run it to upgrade. Set
`ANTHROPIC_API_KEY=…` to skip the interactive Claude login, or `--bin ./atelierd` to install a binary you built.
Releases come from `.github/workflows/release.yml` (push a `v*` tag).

### Or push it from your Mac

No release published yet, or you're changing the server? From a checkout, with ssh access to the box:

```
ATELIER_DEPLOY_HOST=root@my-vps ANTHROPIC_API_KEY=… ./scripts/deploy-server.sh --setup
```

`--setup` (first time only) installs a C compiler and rustup if missing, rsyncs your working tree, builds `atelierd`
there, and runs `install-server.sh` with that binary, so the box ends up exactly as with the one-liner. Without
`--setup` it is the dev loop: sync, incremental build, restart (`--logs` follows the service log afterwards). The ssh
user must be root or have passwordless sudo. Builds need roughly 2 GB of RAM; add swap on the smallest boxes.
`ATELIER_DEPLOY_SSH_OPTS`, `ATELIER_DEPLOY_SRC` and `ATELIER_DEPLOY_SERVICE` are described in the script's header.

### Pointing the desktop app at it

Click the connection indicator in the bottom strip (*Connected*, *Reconnecting…*) to open the server settings, enter
the server's tailnet address (`100.x.y.z` or its MagicDNS name), and **Connect**. Leave the token empty on your own
devices; a tagged or shared device needs the one in `~atelier/.atelier/token`.

The desktop app also records the choice in `~/.atelier/remote.json` (`{"url": "100.x.y.z"}`, plus `"token"` if one was
given), and from the next launch it only connects: it starts no local server and installs no login item. You can write
that file yourself instead, or set `ATELIER_URL` (and `ATELIER_TOKEN`). To go back, use **Use a local server instead**
in the settings, or delete the file, then relaunch. Sessions already on a local server stay there; a server the app
installed earlier keeps running until you stop it (`launchctl bootout gui/$UID/sh.atelier.server`).

"Open in terminal/editor/Finder" is hidden for a remote server, because the paths are on the server.

## macOS

Atelier.app bundles `atelierd` and, on launch, installs `~/Library/LaunchAgents/sh.atelier.server.plist`
(`RunAtLoad`, `KeepAlive`, log in `~/.atelier/atelierd.log`) and loads it with `launchctl bootstrap gui/$UID`. The
server therefore starts at login and keeps running when the app quits. After an app upgrade the plist is rewritten if
the app moved, and the server is restarted if it is older than the app. Footer → connection → *Server* shows its
status and has a restart button.

Server settings go in `~/.atelier/env` (`KEY=VALUE` lines, `ATELIER_*` only), because an app started from Finder has no
shell environment. To reach the server from your phone over Tailscale:

```
echo ATELIER_LISTEN_TAILSCALE=1 >> ~/.atelier/env
```

then relaunch Atelier (it rewrites the plist and reloads the server when the file changes).

If launchd can't be used the app falls back to starting the server itself (it then survives quitting the app but not a
restart or logout) and says so in that panel. To remove the login item:
`launchctl bootout gui/$UID/sh.atelier.server && rm ~/Library/LaunchAgents/sh.atelier.server.plist`.

## Linux by hand

The installer above does this for you. To do it yourself as a user service: install `atelierd` somewhere on disk, then `~/.config/systemd/user/atelierd.service`:

```ini
[Unit]
Description=Atelier server

[Service]
ExecStart=%h/.local/bin/atelierd
Restart=always
# Agents (claude, git) must be on PATH.
Environment=PATH=%h/.local/bin:/usr/local/bin:/usr/bin:/bin
# Reachable from your tailnet; see DESIGN.md.
# Environment=ATELIER_LISTEN_TAILSCALE=1

[Install]
WantedBy=default.target
```

```
systemctl --user daemon-reload
systemctl --user enable --now atelierd
loginctl enable-linger $USER     # keep it running when you're logged out
journalctl --user -u atelierd -f
```

The token for remote clients is in `~/.atelier/token`.
