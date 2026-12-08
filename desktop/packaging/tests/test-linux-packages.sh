#!/usr/bin/env bash
# Run inside a fresh user's D-Bus session and Xvfb on the packaging runner.
set -euo pipefail
bundle=$(realpath "${1:?expected bundle directory}")
version=${2:?expected candidate version}
deb="$bundle/deb/Tetituts_${version}_amd64.deb"
image="$bundle/appimage/Tetituts_${version}_amd64.AppImage"
[[ $(dpkg-deb --show --showformat='${Package} ${Version} ${Architecture}' "$deb") == "tetituts $version amd64" ]]
file "$image" | grep -E 'ELF 64-bit.*x86-64'
if dpkg-query -W tetituts >/dev/null 2>&1; then
  echo "Expected a runner without an existing Tetituts installation." >&2
  exit 1
fi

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
  if [[ "$installed" == true ]]; then sudo dpkg --purge tetituts; fi
  rm -rf -- "$work"
}
trap cleanup EXIT
cd "$work"
export XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache"
export XDG_RUNTIME_DIR="$work/runtime" GDK_BACKEND=x11
mkdir -m 700 "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_RUNTIME_DIR" "$work/downloads"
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
      xdotool search --all --onlyvisible --pid "$app_pid" --name '^Tetituts$' >/dev/null; then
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
launch /usr/bin/tetituts-desktop /usr/bin/tetituts-desktop smoke-deb 45164
sudo dpkg --purge tetituts
installed=false
[[ ! -e /usr/bin/tetituts-desktop ]]

# Run the AppImage payload without a FUSE mount or access to the Debian executable.
"$image" --appimage-extract > /dev/null
export APPIMAGE="$image" APPDIR="$work/squashfs-root"
# An X11 user can disable the system Downloads directory and choose a folder in Tetituts.
rm -- "$XDG_CONFIG_HOME/user-dirs.dirs"
launch "$APPDIR/AppRun" "$APPDIR/usr/bin/tetituts-desktop" smoke-image 45165
