#!/usr/bin/env bash
# Installs the Fill Tax systemd units for this checkout: fills in @USER@ (the user running
# this script) and @REPO@ (this repo's path), checks them and reloads systemd.
# Nothing is enabled or started; see docs/DEPLOY.md.
#
# Usage (from the repo root): deploy/systemd/install.sh
set -euo pipefail

REPO="$(cd "$(dirname "$0")/../.." && pwd)"
RUN_AS="${SUDO_USER:-$USER}"
[ "$RUN_AS" != "root" ] || { echo "run as the user the services should run as (sudo is used where needed)" >&2; exit 1; }
[ -x "$REPO/target/release/filltax" ] || { echo "build first: $REPO/target/release/filltax is missing" >&2; exit 1; }
[ -r "$REPO/.env" ] || { echo "$REPO/.env is missing" >&2; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
for unit in "$REPO"/deploy/systemd/*.slice "$REPO"/deploy/systemd/*.service "$REPO"/deploy/systemd/*.timer; do
    sed -e "s#@USER@#$RUN_AS#g" -e "s#@REPO@#$REPO#g" "$unit" > "$tmp/$(basename "$unit")"
done
sudo install -m 0644 -t /etc/systemd/system "$tmp"/*.slice "$tmp"/*.service "$tmp"/*.timer
sudo systemd-analyze verify /etc/systemd/system/filltax.slice /etc/systemd/system/filltax-*.service /etc/systemd/system/filltax-*.timer
sudo systemctl daemon-reload
echo "installed: $(cd "$tmp" && ls | tr '\n' ' ')(user $RUN_AS, repo $REPO)"
