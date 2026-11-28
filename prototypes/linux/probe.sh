#!/bin/sh
set -eu

case ${XDG_SESSION_TYPE:-} in
    x11|wayland) session=$XDG_SESSION_TYPE ;;
    '')
        if [ -n "${WAYLAND_DISPLAY:-}" ]; then
            session=wayland
        elif [ -n "${DISPLAY:-}" ]; then
            session=x11
        else
            session=unknown
        fi
        ;;
    *) session=unknown ;;
esac
printf 'session=%s\n' "$session"

portal=org.freedesktop.portal.Desktop
object=/org/freedesktop/portal/desktop

dbus_call() {
    busctl --user --no-pager --auto-start=no --allow-interactive-authorization=no --timeout=3 call "$@"
}

if [ "$session" = unknown ]; then
    status=not_checked_no_graphical_session
elif ! command -v busctl >/dev/null 2>&1; then
    status=busctl_missing
elif owner=$(dbus_call org.freedesktop.DBus /org/freedesktop/DBus \
    org.freedesktop.DBus NameHasOwner s "$portal" 2>/dev/null); then
    case $owner in
        'b false') status=portal_not_running ;;
        'b true')
            if interfaces=$(dbus_call "$portal" "$object" \
                org.freedesktop.DBus.Introspectable Introspect 2>/dev/null); then
                case $interfaces in
                    's "<'*) status=available ;;
                    *) status=query_failed ;;
                esac
            else
                status=query_failed
            fi
            ;;
        *) status=query_failed ;;
    esac
else
    status=query_failed
fi
printf 'portal=%s\n' "$status"

report_interface() {
    role=$1
    interface=org.freedesktop.portal.$2
    result=$status
    if [ "$status" = available ]; then
        case $interfaces in
            *"<interface name=\\\"$interface\\\""*)
                result=query_failed
                if reply=$(dbus_call "$portal" "$object" org.freedesktop.DBus.Properties \
                    Get ss "$interface" version 2>/dev/null); then
                    case $reply in
                        'v u '*)
                            version=${reply#v u }
                            case $version in
                                ''|*[!0-9]*) ;;
                                *) result="available version=$version" ;;
                            esac
                            ;;
                    esac
                fi
                ;;
            *) result=interface_missing ;;
        esac
    fi
    printf '%s=%s\n' "$role" "$result"
}

report_interface controller_input_capture InputCapture
report_interface target_input_injection RemoteDesktop
report_interface screen_cast ScreenCast
printf 'native_input_capture=untested\nnative_input_injection=untested\n'
