#!/usr/bin/env bash
# Read-only check that Fill Tax runs under its caps: filltax.slice, every Fill Tax service and
# clickhouse-server, against this checkout's unit files. For each unit it shows the slice it runs
# in, its MemoryMax and its OOMScoreAdjust as systemd has them loaded and, while it runs, as the
# kernel applies them (in brackets: its cgroup's memory.max and its main process's
# oom_score_adj). It changes nothing and needs no sudo. Exits 1 if anything differs.
#
# Usage (from the repo root): deploy/check-caps.sh
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
CG=/sys/fs/cgroup
SLICE=filltax.slice
bad=0

# Key=value from a unit file; the last one wins, as in systemd.
want() { sed -n "s/^$2=//p" "$1" | tail -n 1; }
# 512M -> bytes, as systemctl show prints them.
bytes() {
    case "$1" in
        '' | infinity) echo infinity ;;
        *K) echo $((${1%K} * 1024)) ;;
        *M) echo $((${1%M} * 1048576)) ;;
        *G) echo $((${1%G} * 1073741824)) ;;
        *) echo "$1" ;;
    esac
}
mib() { case "$1" in *[!0-9]* | '') echo "$1" ;; *) echo "$(($1 / 1048576))M" ;; esac; }
prop() { systemctl show "$1" -p "$2" --value; }
joined() { local out; out=$(printf '%s; ' "$@"); echo "${out%; }"; }
live() { [ -r "$1" ] && cat "$1" || echo -; }

printf '%-27s %-9s %-14s %-17s %-17s %s\n' UNIT STATE SLICE 'MemoryMax (live)' 'OOMScore (live)' RESULT

# The slice: its own cap, and no swap.
w_mem=$(bytes "$(want "$REPO/deploy/systemd/$SLICE" MemoryMax)")
w_swap=$(bytes "$(want "$REPO/deploy/systemd/$SLICE" MemorySwapMax)")
mem=$(prop "$SLICE" MemoryMax)
swap=$(prop "$SLICE" MemorySwapMax)
l_mem=$(live "$CG/$SLICE/memory.max")
l_swap=$(live "$CG/$SLICE/memory.swap.max")
why=()
[ "$(prop "$SLICE" LoadState)" = loaded ] || why+=("not installed: deploy/systemd/install.sh")
[ "$(prop "$SLICE" NeedDaemonReload)" != yes ] || why+=("unit file changed: sudo systemctl daemon-reload")
[ "$mem" = "$w_mem" ] || why+=("MemoryMax should be $(mib "$w_mem")")
[ "$swap" = "$w_swap" ] || why+=("MemorySwapMax should be $w_swap")
[ "$l_mem" = - ] || [ "$l_mem" = "$w_mem" ] || why+=("kernel has memory.max $(mib "$l_mem")")
[ "$l_swap" = - ] || [ "$l_swap" = "$w_swap" ] || why+=("kernel has memory.swap.max $l_swap")
result="ok"
[ ${#why[@]} -eq 0 ] || { result="$(joined "${why[@]}")"; bad=1; }
printf '%-27s %-9s %-14s %-17s %-17s %s\n' "$SLICE" "$(prop "$SLICE" ActiveState)" - \
    "$(mib "$mem") ($(mib "$l_mem"))" "swap $swap ($l_swap)" "$result"

# Each unit: the file that sets its caps.
units=()
for f in "$REPO"/deploy/systemd/*.service; do units+=("$(basename "$f")=$f"); done
units+=("clickhouse-server.service=$REPO/deploy/clickhouse/clickhouse-server.service.d/filltax-limits.conf")

for entry in "${units[@]}"; do
    unit=${entry%%=*}
    file=${entry#*=}
    w_slice=$(want "$file" Slice)
    w_mem=$(bytes "$(want "$file" MemoryMax)")
    w_oom=$(want "$file" OOMScoreAdjust)

    state=$(prop "$unit" ActiveState)
    slice=$(prop "$unit" Slice)
    mem=$(prop "$unit" MemoryMax)
    oom=$(prop "$unit" OOMScoreAdjust)
    cgroup=$(prop "$unit" ControlGroup)
    pid=$(prop "$unit" MainPID)
    l_mem=-
    l_oom=-
    if [ "$state" = active ] && [ -n "$cgroup" ]; then
        l_mem=$(live "$CG$cgroup/memory.max")
        [ "${pid:-0}" = 0 ] || l_oom=$(live "/proc/$pid/oom_score_adj")
    fi
    [ "$l_mem" != max ] || l_mem=infinity

    why=()
    if [ "$(prop "$unit" LoadState)" != loaded ]; then
        why+=("not installed")
    else
        [ "$(prop "$unit" NeedDaemonReload)" != yes ] || why+=("unit file changed: sudo systemctl daemon-reload")
        [ "$slice" = "$w_slice" ] || why+=("in $slice, should be $w_slice")
        [ "$mem" = "$w_mem" ] || why+=("MemoryMax should be $(mib "$w_mem")")
        [ "$oom" = "$w_oom" ] || why+=("OOMScoreAdjust should be $w_oom")
        if [ "$state" = active ]; then
            case "$cgroup" in "/$w_slice/"*) ;; *) why+=("runs in $cgroup: restart it") ;; esac
            [ "$l_mem" = - ] || [ "$l_mem" = "$w_mem" ] || why+=("running with $(mib "$l_mem"): restart it")
            [ "$l_oom" = - ] || [ "$l_oom" = "$w_oom" ] || why+=("running with oom_score_adj $l_oom: restart it")
        fi
    fi
    result="ok"
    [ ${#why[@]} -eq 0 ] || { result="$(joined "${why[@]}")"; bad=1; }
    printf '%-27s %-9s %-14s %-17s %-17s %s\n' "$unit" "$state" "$slice" \
        "$(mib "$mem") ($(mib "$l_mem"))" "$oom ($l_oom)" "$result"
done

[ "$bad" = 0 ] && echo "all caps in place" || { echo "some caps differ: see RESULT" >&2; exit 1; }
