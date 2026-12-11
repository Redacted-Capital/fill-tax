#!/usr/bin/env bash
# Installs the nginx site for Fill Tax: <hostname> over HTTPS -> the API on 127.0.0.1:8095.
# For a host whose nginx already serves the domain: by default it reuses the certificate nginx
# already has (set SSL_CERT and SSL_KEY to pick another) and refuses one that doesn't cover the
# hostname. It tests the whole config and, if the test fails or reports a hostname clash, puts
# everything back as it was. It never reloads nginx: do that yourself once it passes.
#
# Usage (from the repo root): deploy/nginx/install.sh filltax.example.com
set -euo pipefail

HOST="${1:?usage: deploy/nginx/install.sh <hostname>}"
[[ "$HOST" =~ ^[A-Za-z0-9.-]+$ ]] || { echo "invalid hostname: $HOST" >&2; exit 1; }
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
NGINX_DIR="${NGINX_DIR:-/etc/nginx}"
SITE="$NGINX_DIR/sites-available/zz-filltax.conf"
LINK="$NGINX_DIR/sites-enabled/zz-filltax.conf"

# the first certificate in nginx's current config (kept in memory only, never printed)
conf="$(sudo nginx -T 2>/dev/null)"
first() { awk -v d="$1" '$1 == d { gsub(";", "", $2); print $2; exit }' <<<"$conf"; }
CERT="${SSL_CERT:-$(first ssl_certificate)}"
KEY="${SSL_KEY:-$(first ssl_certificate_key)}"
unset conf
[ -n "$CERT" ] && [ -n "$KEY" ] || { echo "no certificate in nginx's config: set SSL_CERT and SSL_KEY" >&2; exit 1; }
sudo openssl x509 -in "$CERT" -noout -checkhost "$HOST" | grep -q 'does match' \
    || { echo "$CERT does not cover $HOST: set SSL_CERT and SSL_KEY" >&2; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
sed -e "s#@SERVER_NAME@#$HOST#g" -e "s#@SSL_CERT@#$CERT#g" -e "s#@SSL_KEY@#$KEY#g" "$REPO/deploy/nginx/filltax.conf" > "$tmp/site"

# remember what was there, to put it back if the test fails
had_site=0; had_link=0
if [ -e "$SITE" ]; then had_site=1; sudo cp -p "$SITE" "$tmp/old"; fi
[ -L "$LINK" ] && had_link=1
restore() {
    if [ "$had_site" = 1 ]; then sudo install -m 0644 "$tmp/old" "$SITE"; else sudo rm -f "$SITE"; fi
    [ "$had_link" = 1 ] || sudo rm -f "$LINK"
}

sudo install -m 0644 "$tmp/site" "$SITE"
sudo ln -sfn "$SITE" "$LINK"
if out="$(sudo nginx -t 2>&1)" && ! grep -q 'conflicting server name' <<<"$out"; then
    echo "$out"
    echo "installed $SITE for $HOST (certificate $CERT); nginx not reloaded yet"
else
    echo "$out" >&2
    restore
    echo "nginx -t failed or found a hostname clash: put back as it was; nginx not reloaded" >&2
    exit 1
fi
