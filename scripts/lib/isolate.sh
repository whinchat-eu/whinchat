# shellcheck shell=sh
# Sourced by the test scripts: they run against scratch folders, never the real profile.
#
# - XDG_CONFIG_HOME, XDG_DATA_HOME, XDG_CACHE_HOME, XDG_STATE_HOME: a value the caller set
#   outside $HOME/.config, $HOME/.local and $HOME/.cache is kept (a run that is isolated
#   already stays as it is); any other (unset, relative, or one of the real folders) is
#   replaced by a scratch folder below ${TMPDIR:-/tmp}, which is removed again on exit.
# - WHINCHAT_NO_KEYRING=1 and a D-Bus session address that leads nowhere.
# - Then every XDG value is checked: one that is still unset or in the real folders stops
#   the script at once (exit 99).
#
# Podman keeps its image store below XDG_DATA_HOME, so a script that runs containers sets
# ISOLATE_PODMAN=1 before it sources this file: the store the user's podman uses (podman
# info, read before the XDG values change) is written to a storage.conf that
# CONTAINERS_STORAGE_CONF names, and the images stay available. The user's
# containers.conf and registries.conf (below the real XDG_CONFIG_HOME) are passed on through
# CONTAINERS_CONF and CONTAINERS_REGISTRIES_CONF. A CONTAINERS_STORAGE_CONF the caller set
# is kept. Only the image store is shared: no profile data lives there.
#
# The scratch folder is removed by an EXIT trap; a script that sets an EXIT trap of its own
# afterwards calls isolate_cleanup in it.

: "${HOME:?isolate.sh: HOME is not set}"
_iso_home=$(realpath -m -- "$HOME" 2>/dev/null) || _iso_home=$HOME
_iso_dir=

isolate_cleanup() {
    [ -z "$_iso_dir" ] || rm -rf -- "$_iso_dir"
    _iso_dir=
}

# A script that runs itself again (scripts/lib/egress.sh) hands its scratch folder on; only
# that run takes it (and removes it), not the scripts it starts.
if [ -n "${ISOLATE_SCRATCH:-}" ] && [ -d "$ISOLATE_SCRATCH" ]; then
    _iso_dir=$ISOLATE_SCRATCH
    trap isolate_cleanup EXIT
fi
unset ISOLATE_SCRATCH

# Exit status 0 when $1 is unset, relative, or inside the real profile folders.
_iso_real() {
    case ${1:-} in /*) ;; *) return 0 ;; esac
    _iso_p=$(realpath -m -- "$1" 2>/dev/null) || _iso_p=$1
    case $_iso_p/ in
        "$_iso_home"/ | "$_iso_home"/.config/* | "$_iso_home"/.local/* | "$_iso_home"/.cache/*) return 0 ;;
    esac
    return 1
}

_iso_scratch() {
    [ -n "$_iso_dir" ] && return 0
    _iso_dir=$(mktemp -d "${TMPDIR:-/tmp}/whinchat-iso.XXXXXX") || { echo "isolate.sh: no scratch folder" >&2; exit 99; }
    trap isolate_cleanup EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
}

if [ "${ISOLATE_PODMAN:-0}" = 1 ] && [ -z "${CONTAINERS_STORAGE_CONF:-}" ] && command -v podman >/dev/null 2>&1; then
    _iso_cfg=${XDG_CONFIG_HOME:-$HOME/.config}/containers
    [ ! -f "$_iso_cfg/containers.conf" ] || export CONTAINERS_CONF="${CONTAINERS_CONF:-$_iso_cfg/containers.conf}"
    [ ! -f "$_iso_cfg/registries.conf" ] || export CONTAINERS_REGISTRIES_CONF="${CONTAINERS_REGISTRIES_CONF:-$_iso_cfg/registries.conf}"
    _iso_store=$(podman info --format '{{.Store.GraphDriverName}}|{{.Store.GraphRoot}}|{{.Store.RunRoot}}' 2>/dev/null) || _iso_store=
    if [ -n "$_iso_store" ]; then
        _iso_scratch
        IFS='|' read -r _iso_drv _iso_graph _iso_run <<EOC
$_iso_store
EOC
        printf '[storage]\ndriver = "%s"\ngraphroot = "%s"\nrunroot = "%s"\n' \
            "$_iso_drv" "$_iso_graph" "$_iso_run" > "$_iso_dir/storage.conf"
        export CONTAINERS_STORAGE_CONF="$_iso_dir/storage.conf"
    else
        echo "isolate.sh: podman info failed; podman will use a scratch image store" >&2
    fi
fi

for _iso_v in XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME XDG_STATE_HOME; do
    eval "_iso_val=\${$_iso_v:-}"
    if _iso_real "$_iso_val"; then
        [ -z "$_iso_val" ] || echo "isolate.sh: $_iso_v='$_iso_val' is not isolated; using a scratch folder" >&2
        _iso_scratch
        mkdir -p "$_iso_dir/$_iso_v"
        export "$_iso_v=$_iso_dir/$_iso_v"
    fi
done
export WHINCHAT_NO_KEYRING=1 DBUS_SESSION_BUS_ADDRESS=unix:path=/nonexistent

# The check, independent of what was set above (a TMPDIR below ~/.cache, for example).
for _iso_v in XDG_CONFIG_HOME XDG_DATA_HOME XDG_CACHE_HOME XDG_STATE_HOME; do
    eval "_iso_val=\${$_iso_v:-}"
    if _iso_real "$_iso_val"; then
        echo "isolate.sh: $_iso_v='$_iso_val' is unset or in the real profile folders ($HOME/.config, $HOME/.local, $HOME/.cache); refusing to run" >&2
        exit 99
    fi
done
unset _iso_v _iso_val _iso_p _iso_cfg _iso_store _iso_drv _iso_graph _iso_run
