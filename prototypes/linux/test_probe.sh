#!/bin/sh
set -eu

probe=$(dirname "$0")/probe.sh
mock=$(mktemp -d)
trap 'rm -rf "$mock"' EXIT

cat > "$mock/busctl" <<'EOF'
#!/bin/sh
set -eu
printf 'called\n' >> "$BUSCTL_LOG"
[ "$1 $2 $3 $4 $5 $6" = '--user --no-pager --auto-start=no --allow-interactive-authorization=no --timeout=3 call' ] || exit 99
shift 6
case "$1 $2 $3 $4" in
    'org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner')
        [ "$5 $6" = 's org.freedesktop.portal.Desktop' ] || exit 99
        case $MOCK in
            stopped) printf 'b false\n' ;;
            no_bus) exit 1 ;;
            *) printf 'b true\n' ;;
        esac
        ;;
    'org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop org.freedesktop.DBus.Introspectable Introspect')
        [ "$MOCK" != failed ] || exit 1
        printf '%s\n' 's "<node>\n  <interface name=\"org.freedesktop.portal.InputCapture\">\n  </interface>\n  <interface name=\"org.freedesktop.portal.RemoteDesktop\">\n  </interface>\n</node>"'
        ;;
    'org.freedesktop.portal.Desktop /org/freedesktop/portal/desktop org.freedesktop.DBus.Properties Get')
        case "$5 $6 $7" in
            'ss org.freedesktop.portal.InputCapture version') printf 'v u 2\n' ;;
            'ss org.freedesktop.portal.RemoteDesktop version') exit 1 ;;
            *) exit 99 ;;
        esac
        ;;
    *) exit 99 ;;
esac
EOF
chmod +x "$mock/busctl"

expect() {
    expected=$1
    shift
    actual=$(env PATH="$mock" BUSCTL_LOG="$mock/calls" "$@" /bin/sh "$probe")
    if [ "$actual" != "$expected" ]; then
        printf 'Expected:\n%s\nGot:\n%s\n' "$expected" "$actual" >&2
        exit 1
    fi
}

check() {
    session=$1 portal=$2 controller=$3 target=$4 screen=$5
    shift 5
    expect "session=$session
portal=$portal
controller_input_capture=$controller
target_input_injection=$target
screen_cast=$screen
native_input_capture=untested
native_input_injection=untested" "$@"
}

check wayland available 'available version=2' query_failed interface_missing \
    MOCK=partial XDG_SESSION_TYPE=wayland WAYLAND_DISPLAY= DISPLAY=:0
check x11 portal_not_running portal_not_running portal_not_running portal_not_running \
    MOCK=stopped XDG_SESSION_TYPE=x11 WAYLAND_DISPLAY=wayland-0 DISPLAY=:0
check wayland query_failed query_failed query_failed query_failed \
    MOCK=failed XDG_SESSION_TYPE= WAYLAND_DISPLAY=wayland-0 DISPLAY=:0
check x11 query_failed query_failed query_failed query_failed \
    MOCK=no_bus XDG_SESSION_TYPE= WAYLAND_DISPLAY= DISPLAY=:0

skipped=not_checked_no_graphical_session
: > "$mock/calls"
check unknown "$skipped" "$skipped" "$skipped" "$skipped" \
    MOCK=partial XDG_SESSION_TYPE=tty WAYLAND_DISPLAY=wayland-0 DISPLAY=:0
check unknown "$skipped" "$skipped" "$skipped" "$skipped" \
    MOCK=partial XDG_SESSION_TYPE= WAYLAND_DISPLAY= DISPLAY=
if [ -s "$mock/calls" ]; then
    printf 'Unexpected busctl call for an unidentified graphical session\n' >&2
    exit 1
fi

rm "$mock/busctl"
check wayland busctl_missing busctl_missing busctl_missing busctl_missing \
    XDG_SESSION_TYPE=wayland WAYLAND_DISPLAY=wayland-0 DISPLAY=
printf 'Linux probe tests passed\n'
