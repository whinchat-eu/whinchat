#!/bin/sh
# Tests scripts/lib/isolate.sh: scratch folders for unset or real XDG values, kept isolated
# ones, removal on exit, and the stop when the scratch would land in the real profile.
set -eu
lib=$(cd "$(dirname "$0")/.." && pwd)/scripts/lib/isolate.sh
T=$(mktemp -d "${TMPDIR:-/tmp}/whinchat-isotest.XXXXXX")
trap 'rm -rf "$T"' EXIT
fails=0
ok() { echo "ok   $1"; }
bad() { echo "FAIL $1"; fails=$((fails + 1)); }
# run <env...>: sources the library in a clean shell, prints the four values and the scratch.
run() {
    env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_CACHE_HOME -u XDG_STATE_HOME -u CONTAINERS_STORAGE_CONF \
        TMPDIR="$T" "$@" sh -c '. "$1"; echo "$XDG_CONFIG_HOME $XDG_DATA_HOME $XDG_CACHE_HOME $XDG_STATE_HOME $WHINCHAT_NO_KEYRING $DBUS_SESSION_BUS_ADDRESS"' _ "$lib"
}

out=$(run) || bad "unset values: runs"
case $out in "$T"/whinchat-iso.*/XDG_CONFIG_HOME\ "$T"/*/XDG_DATA_HOME\ *XDG_CACHE_HOME\ *XDG_STATE_HOME\ 1\ unix:path=/nonexistent) ok "unset values get scratch folders" ;;
    *) bad "unset values get scratch folders: $out" ;; esac
[ -z "$(ls -A "$T")" ] && ok "the scratch folder is removed on exit" || bad "scratch left: $(ls -A "$T")"

out=$(run XDG_CONFIG_HOME="$T/c" XDG_DATA_HOME="$T/d" XDG_CACHE_HOME="$T/x" XDG_STATE_HOME="$T/s") || bad "isolated values: runs"
[ "$out" = "$T/c $T/d $T/x $T/s 1 unix:path=/nonexistent" ] && ok "isolated values are kept" || bad "isolated values are kept: $out"

out=$(run XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share" XDG_CACHE_HOME=relative XDG_STATE_HOME="$T/s" 2>/dev/null) || bad "real values: runs"
case $out in "$T"/whinchat-iso.*/XDG_CONFIG_HOME\ *XDG_DATA_HOME\ *XDG_CACHE_HOME\ "$T/s "*) ok "real and relative values are replaced" ;;
    *) bad "real and relative values are replaced: $out" ;; esac

# A run again (scripts/lib/egress.sh) takes the scratch folder of the first and removes it; a
# script that it starts does not.
mkdir -p "$T/handed/XDG_CONFIG_HOME"
env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_CACHE_HOME -u XDG_STATE_HOME TMPDIR="$T" \
    ISOLATE_SCRATCH="$T/handed" XDG_CONFIG_HOME="$T/handed/XDG_CONFIG_HOME" \
    sh -c '. "$1"; env | grep -c "^ISOLATE_SCRATCH=" > "$2/child"; [ -d "$2/handed" ]' _ "$lib" "$T" \
    && [ "$(cat "$T/child")" = 0 ] && [ ! -d "$T/handed" ] \
    && ok "a scratch folder handed on is taken, removed, and not handed further" \
    || bad "a scratch folder handed on: $(ls -A "$T")"
rm -f "$T/child"

status=0
# A home of its own: the real one is never written to.
mkdir -p "$T/home/.cache"
env -u XDG_CONFIG_HOME HOME="$T/home" TMPDIR="$T/home/.cache" sh -c '. "$1"' _ "$lib" 2>"$T/err" || status=$?
[ "$status" = 99 ] && grep -q "refusing to run" "$T/err" && ok "a scratch below ~/.cache stops the script" || bad "scratch below ~/.cache: status $status"

echo; [ "$fails" -eq 0 ] && echo "isolate.sh: all tests passed" || echo "isolate.sh: $fails FAILED"
exit "$fails"
