#!/usr/bin/env bash
# Run inside a fresh user's D-Bus session and Xvfb on the packaging runner.
set -euo pipefail
bundle=$(realpath "${1:?expected bundle directory}")
version=${2:?expected candidate version}
app_id=${3:-local.tetituts.desktop}
[[ "$app_id" == local.tetituts.desktop || "$app_id" == local.tetituts.desktop.qa ]]
product=Tetituts
package=tetituts
executable=tetituts-desktop
title=Tetituts
if [[ "$app_id" == local.tetituts.desktop.qa ]]; then
  product=Tetituts-QA
  package=tetituts-qa
  executable=tetituts-qa
  title="Tetituts QA"
fi
deb="$bundle/deb/${product}_${version}_amd64.deb"
image="$bundle/appimage/${product}_${version}_amd64.AppImage"
[[ $(dpkg-deb --show --showformat='${Package} ${Version} ${Architecture}' "$deb") == "$package $version amd64" ]]
# Tauri supplies these dependencies for a GTK build with the tray feature.
deps=$(dpkg-deb -f "$deb" Depends | tr ',' '\n' | awk '{print $1}')
for library in libwebkit2gtk-4.1-0 libgtk-3-0 libayatana-appindicator3-1; do
  [[ $(grep -Fxc "$library" <<< "$deps") == 1 ]] || {
    echo "Debian dependency missing or repeated: $library" >&2
    exit 1
  }
done
file "$image" | grep -E 'ELF 64-bit.*x86-64'
if dpkg-query -W "$package" >/dev/null 2>&1; then
  echo "Expected a runner without an existing Tetituts installation." >&2
  exit 1
fi

tests=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
app_pid=
installed=false
stop_app() {
  if [[ -n "$app_pid" ]]; then
    kill -TERM -- "-$app_pid" 2>/dev/null || true
    wait "$app_pid" 2>/dev/null || true
    app_pid=
  fi
}
cleanup() {
  stop_app
  if [[ "$installed" == true ]]; then sudo dpkg --purge "$package"; fi
  rm -rf -- "$work"
}
trap cleanup EXIT
cd "$work"
# Check both payloads before installing the Debian package. AppImage tools
# adjust RPATH, so comparing whole-file hashes would reject valid images.
dpkg-deb --extract "$deb" deb
"$image" --appimage-extract > /dev/null
flags=()
if [[ "$app_id" == local.tetituts.desktop.qa ]]; then flags+=(--qa); fi
python3 -B "$tests/../verify_linux_payload.py" "${flags[@]}" \
  "$bundle/../$executable" "deb/usr/bin/$executable" "squashfs-root/usr/bin/$executable"
for binary in "deb/usr/bin/$executable" "squashfs-root/usr/bin/$executable"; do
  python3 -B "$tests/../verify_ui_assets.py" "$binary"
done
export HOME="$work/home"
export XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache"
export XDG_RUNTIME_DIR="$work/runtime" GDK_BACKEND=x11
mkdir -m 700 "$HOME" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_RUNTIME_DIR" "$work/downloads"
printf 'XDG_DOWNLOAD_DIR="%s"\n' "$work/downloads" > "$XDG_CONFIG_HOME/user-dirs.dirs"
printf '%s' 'ephemeral-fixture' | gnome-keyring-daemon --daemonize --unlock --components=secrets > /dev/null

launch() {
  local entry=$1 executable=$2 profile=$3 port=$4 status=0
  timeout 15 "$entry" --self-test ui > "$profile.log" 2>&1 || status=$?
  if [[ "$status" != 2 ]] || ! grep -Fq 'is only available in builds with the dev-hooks feature' "$profile.log"; then
    cat "$profile.log" >&2
    echo "$profile distribution self-test returned $status" >&2
    return 1
  fi
  setsid "$entry" --profile "$profile" --port "$port" > "$profile.log" 2>&1 &
  app_pid=$!
  for ((i=0; i<100; i++)); do
    kill -0 "$app_pid" 2>/dev/null || break
    if [[ $(readlink "/proc/$app_pid/exe") == "$executable" ]] &&
      ss -Hltnp "sport = :$port" | grep -Fq "pid=$app_pid," &&
      xdotool search --all --onlyvisible --pid "$app_pid" --name "^${title}$" >/dev/null; then
      [[ -f "$XDG_CONFIG_HOME/$app_id/profiles/$profile/profile.lock" ]]
      # Inspect only item paths on the disposable bus, never secret bytes.
      local items
      items=$(gdbus call --session --dest org.freedesktop.secrets \
        --object-path /org/freedesktop/secrets --method org.freedesktop.Secret.Service.SearchItems \
        "{'service':'$app_id','username':'device-identity-v1/$profile'}")
      [[ "$items" == *"/org/freedesktop/secrets/collection/"* ]] || {
        echo "$profile did not create a separate credential for $app_id" >&2
        return 1
      }
      echo "$profile displayed its packaged window and listened on port $port"
      stop_app
      return 0
    fi
    sleep 0.25
  done
  cat "$profile.log" >&2
  echo "$profile failed to launch its packaged executable, window and listener" >&2
  return 1
}

installed=true
sudo dpkg --install "$deb"
cmp "deb/usr/bin/$executable" "/usr/bin/$executable"
launch "/usr/bin/$executable" "/usr/bin/$executable" smoke-deb 45164
if [[ "$app_id" == local.tetituts.desktop.qa ]]; then
  /usr/bin/python3 -B "$tests/test-linux-login.py"
fi
sudo dpkg --purge "$package"
installed=false
[[ ! -e "/usr/bin/$executable" ]]

# Run the AppImage payload without a FUSE mount or access to the Debian executable.
export APPIMAGE="$image" APPDIR="$work/squashfs-root"
[[ -s "$APPDIR/usr/lib/libayatana-appindicator3.so.1" ]]
[[ -s "$APPDIR/usr/share/doc/libayatana-appindicator3-1/copyright" ]]
# An X11 user can disable the system Downloads directory and choose a folder in Tetituts.
rm -- "$XDG_CONFIG_HOME/user-dirs.dirs"
launch "$APPDIR/AppRun" "$APPDIR/usr/bin/$executable" smoke-image 45165
