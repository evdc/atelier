#!/bin/sh
# Push the working tree to your VPS, build atelierd there and restart the service: the dev loop for server changes.
# Run from the repo root on your Mac.
#
#   ATELIER_DEPLOY_HOST=root@my-vps ./scripts/deploy-server.sh --setup   # first time: also install Rust, the user, the unit
#   ATELIER_DEPLOY_HOST=root@my-vps ./scripts/deploy-server.sh           # afterwards: sync, build, restart
#   ./scripts/deploy-server.sh --logs        # follow the service log after restarting
#
# Builds on the VPS (rsync + an incremental release build) because that needs no cross toolchain on the Mac; the first
# build is slow, later ones only recompile what changed. Uncommitted changes are included, ignored files aren't.
#
# --setup installs the build tools (build-essential, rustup) if missing, then runs scripts/install-server.sh on the box
# with the binary it just built, so it needs no GitHub release. That script's output says what is left to do by hand.
#
# Environment:
#   ANTHROPIC_API_KEY         with --setup: stored on the VPS (/etc/atelierd.env) so agents need no `claude login`
#   ATELIER_DEPLOY_HOST       ssh target, e.g. user@100.x.y.z or a Host from ~/.ssh/config (required)
#   ATELIER_DEPLOY_SSH_OPTS   extra ssh options, e.g. "-i ~/.ssh/hetzner -p 2222"
#   ATELIER_DEPLOY_SRC        where the source lands on the VPS (default: .cache/atelier-src, relative to ~)
#   ATELIER_DEPLOY_SERVICE    systemd unit to restart (default: atelierd)
# The ssh user needs to be root or able to sudo. sudo may ask for a password when installing; --setup needs it
# passwordless, since the install script arrives over stdin. Without --setup the VPS also needs a Rust toolchain and a
# C compiler already.
set -eu

say() { printf '==> %s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

LOGS=""
SETUP=""
for arg in "$@"; do
  case "$arg" in
    --setup) SETUP=1 ;;
    --logs) LOGS=1 ;;
    -h|--help) sed -n '2,26p' "$0"; exit 0 ;;
    *) die "unknown argument $arg" ;;
  esac
done

HOST="${ATELIER_DEPLOY_HOST:-}"
[ -n "$HOST" ] || die "set ATELIER_DEPLOY_HOST (e.g. root@my-vps)"
SRC="${ATELIER_DEPLOY_SRC:-.cache/atelier-src}"
SERVICE="${ATELIER_DEPLOY_SERVICE:-atelierd}"
# Unquoted on purpose: it's a list of options.
# shellcheck disable=SC2086
SSH_OPTS="${ATELIER_DEPLOY_SSH_OPTS:-}"

cd "$(git rev-parse --show-toplevel)"
command -v rsync >/dev/null || die "rsync is required"

# shellcheck disable=SC2086
remote() { ssh -o BatchMode=yes $SSH_OPTS "$HOST" "$@"; }
# With a terminal, so sudo can ask for a password.
# shellcheck disable=SC2086
remote_tty() { ssh -t -o BatchMode=yes $SSH_OPTS "$HOST" "$@"; }

say "syncing source to $HOST:~/$SRC"
remote "mkdir -p '$SRC'"
# Tracked plus untracked-but-not-ignored files, so uncommitted work ships and target/ and node_modules/ don't.
# A file you delete locally lingers remotely until the next full wipe (rm -rf the SRC dir); harmless for builds.
git ls-files -z --cached --others --exclude-standard --deduplicate |
  # shellcheck disable=SC2086
  rsync -az --from0 --files-from=- -e "ssh -o BatchMode=yes $SSH_OPTS" ./ "$HOST:$SRC/"

if [ -n "$SETUP" ]; then
  say "installing build tools on the VPS if missing"
  remote 'set -e; S=; [ "$(id -u)" = 0 ] || S=sudo
    command -v cc >/dev/null || { command -v apt-get >/dev/null || { echo "no C compiler, and no apt-get to install one" >&2; exit 1; }; $S apt-get update -qq && $S apt-get install -y -qq build-essential git curl; }
    [ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
    command -v cargo >/dev/null || curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal' ||
    die "couldn't install the build tools (log above)"
fi

say "building atelierd on the VPS"
# A non-interactive ssh shell doesn't load rustup's profile.
remote "set -e; [ -f \"\$HOME/.cargo/env\" ] && . \"\$HOME/.cargo/env\"; command -v cargo >/dev/null || { echo 'no Rust toolchain on the VPS: curl https://sh.rustup.rs | sh' >&2; exit 1; }; cd '$SRC' && cargo build --release -p atelier-server" ||
  die "the build failed (log above)"

if [ -n "$SETUP" ]; then
  say "running install-server.sh on the VPS"
  # The script goes over stdin, and so does the API key (as a first line), so the key never appears in a process list.
  quoted="$(printf '%s' "${ANTHROPIC_API_KEY:-}" | sed "s/'/'\\\\''/g")"
  {
    [ -n "${ANTHROPIC_API_KEY:-}" ] && printf "ANTHROPIC_API_KEY='%s'; export ANTHROPIC_API_KEY\n" "$quoted"
    cat scripts/install-server.sh
  } | remote "S=; [ \"\$(id -u)\" = 0 ] || S=sudo; \$S sh -s -- --bin '$SRC/target/release/atelierd'" ||
    die "install-server.sh failed (log above)"
  exit 0
fi

say "installing and restarting $SERVICE"
remote_tty "set -e; S=; [ \"\$(id -u)\" = 0 ] || S=sudo; \$S install -m 0755 '$SRC/target/release/atelierd' /usr/local/bin/atelierd.new && \$S mv /usr/local/bin/atelierd.new /usr/local/bin/atelierd && \$S systemctl restart '$SERVICE'"

say "waiting for the server"
up=""
for _ in 1 2 3 4 5 6 7 8 9 10; do
  if health="$(remote 'curl -fsS http://127.0.0.1:7747/health' 2>/dev/null)"; then up=1; break; fi
  sleep 1
done
if [ -z "$up" ]; then
  remote "journalctl -u '$SERVICE' -n 30 --no-pager 2>/dev/null || sudo journalctl -u '$SERVICE' -n 30 --no-pager" >&2 || true
  die "the server didn't come back up (log above)"
fi
say "up: $health"

if [ -n "$LOGS" ]; then
  # shellcheck disable=SC2086
  exec ssh $SSH_OPTS "$HOST" "journalctl -fu '$SERVICE' -n 20"
fi
