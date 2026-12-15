#!/usr/bin/env bash
# Fails if the repo holds anything that looks like a secret. Run before every commit, and with
# --history over every commit before the repo is made public.
#
#   scripts/check-secrets.sh            files that would be committed (tracked + untracked, not ignored)
#   scripts/check-secrets.sh --history  also every commit in the history
#
# Uses gitleaks when it is installed, and always runs its own pattern checks.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

fail=0
history=0
[ "${1:-}" = "--history" ] && history=1

if command -v gitleaks >/dev/null; then
    # only the files that would be committed: a plain `gitleaks dir .` also reads the ignored
    # .env, build output and node_modules
    snap="$(mktemp -d)"
    trap 'rm -rf "$snap"' EXIT
    git ls-files -co --exclude-standard -z | xargs -0 -I{} sh -c '[ -f "$1" ] && mkdir -p "$2/$(dirname "$1")" && cp "$1" "$2/$1" || true' sh {} "$snap"
    (cd "$snap" && gitleaks dir --redact --no-banner --config "$OLDPWD/.gitleaks.toml" .) || fail=1
    if [ "$history" = 1 ]; then gitleaks git --redact --no-banner . || fail=1; fi
else
    echo "gitleaks not installed; running pattern checks only (https://github.com/gitleaks/gitleaks)"
fi

# 1. no env file other than the examples is tracked or about to be
envs="$(git ls-files -co --exclude-standard | grep -E '(^|/)\.env($|\.)' | grep -vE '(^|/)\.env\.example$' || true)"
if [ -n "$envs" ]; then
    echo "env files must not be committed:"; echo "$envs"; fail=1
fi

# 2. secret-shaped strings
patterns=(
    'CG-[A-Za-z0-9]{20,}'                                                  # CoinGecko API key
    '-----BEGIN [A-Z ]*PRIVATE KEY-----'                                   # PEM private key
    '[?&](api[-_]?key|apikey|token|x-token|key)=[A-Za-z0-9_-]{8,}'         # key in a URL
    'https?://[^/[:space:]:@]+:[^/[:space:]@]+@'                           # credentials in a URL
    '\[[[:space:]]*([0-9]{1,3}[[:space:]]*,[[:space:]]*){63}[0-9]{1,3}[[:space:]]*\]'  # Solana keypair bytes
    '(API_KEY|X_TOKEN|PASSWORD|SECRET|PRIVATE_KEY)[A-Z_]*[[:space:]]*[=:][[:space:]]*["'"'"']?[A-Za-z0-9/+_-]{12,}'  # assigned secret
)
files="$(git ls-files -co --exclude-standard | grep -vE '^(Cargo\.lock|crates/filltax-decode/tests/fixtures/)' || true)"
for p in "${patterns[@]}"; do
    # a line marked `secret-scan: allow` is a deliberate, made-up test input
    hits="$(printf '%s\n' "$files" | xargs -I{} grep -nIE -- "$p" {} /dev/null 2>/dev/null | grep -v 'secret-scan: allow' | cut -d: -f1,2 || true)"
    if [ -n "$hits" ]; then
        echo "possible secret (pattern: $p):"; echo "$hits"; fail=1
    fi
done
# fixtures are public mainnet transactions; check them only for keys and credentials
fx="$(git ls-files -co --exclude-standard crates/filltax-decode/tests/fixtures/ || true)"
if [ -n "$fx" ]; then
    hits="$(printf '%s\n' "$fx" | xargs grep -lIE -- 'CG-[A-Za-z0-9]{20,}|PRIVATE KEY|api[-_]?key=' 2>/dev/null || true)"
    [ -z "$hits" ] || { echo "possible secret in fixtures:"; echo "$hits"; fail=1; }
fi

if [ "$history" = 1 ]; then
    for p in 'CG-[A-Za-z0-9]{20,}' '-----BEGIN [A-Z ]*PRIVATE KEY-----' '[?&](api[-_]?key|token|x-token)=[A-Za-z0-9_-]{8,}'; do
        hits="$(git log --all -p --no-color | grep -cE -- "$p" || true)"
        [ "$hits" = 0 ] || { echo "history: $hits line(s) match $p (run gitleaks git . to locate)"; fail=1; }
    done
    leaked_env="$(git log --all --name-only --format= | grep -E '(^|/)\.env($|\.)' | grep -vE '(^|/)\.env\.example$' | sort -u || true)"
    [ -z "$leaked_env" ] || { echo "history contains env files:"; echo "$leaked_env"; fail=1; }
fi

if [ "$fail" = 0 ]; then echo "no secrets found"; else echo "secret check FAILED"; fi
exit "$fail"
