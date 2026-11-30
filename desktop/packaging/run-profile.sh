#!/bin/bash
# Launches the installed Tetituts.app with a profile and port via LaunchServices (never executes the binary directly).
if [ -z "${BASH_VERSION:-}" ] || shopt -oq posix 2>/dev/null; then exec /bin/bash "$0" "$@"; fi
set -euo pipefail

usage() {
  cat <<'USAGE'
Usage: run-profile.sh <profile> <port> [VAR=value ...]

Runs: open -n [--env VAR=value]... <installed Tetituts.app> --args --profile <profile> --port <port>
Does not wait for the app. VAR=value pairs reach the app only through `open --env`.
App location: ${TETITUTS_DEV_HOME:-$HOME/Applications/Tetituts-dev}/Tetituts.app
  profile  [A-Za-z0-9._-]+      port  1..65535      VAR  [A-Za-z_][A-Za-z0-9_]*
Exit codes: 0 launched, 1 open failed, 2 bad arguments or no installed bundle.
USAGE
}

die_usage() { echo "$1" >&2; usage >&2; exit 2; }

case "${1:-}" in -h|--help) usage; exit 0 ;; esac
[[ $# -ge 2 ]] || die_usage "Expected <profile> and <port>"
profile=$1; port=$2; shift 2
# Same rule as desktop/src/profile.rs (K-9 on papan): 1..32 chars, not . / .., no leading -, not "default".
lower=$(printf '%s' "$profile" | tr '[:upper:]' '[:lower:]')
[[ "$profile" =~ ^[A-Za-z0-9._-]{1,32}$ && "$profile" != "." && "$profile" != ".." && "$profile" != -* && "$lower" != "default" ]] \
  || die_usage "Invalid profile: $profile"
[[ "$port" =~ ^[0-9]{1,5}$ ]] && (( 10#$port >= 1 && 10#$port <= 65535 )) || die_usage "Invalid port (1..65535): $port"
port=$((10#$port))
env_args=(); env_names=()
for pair in "$@"; do
  [[ "$pair" =~ ^[A-Za-z_][A-Za-z0-9_]*= ]] || die_usage "Invalid argument (expected VAR=value): ${pair%%=*}"
  env_args+=(--env "$pair"); env_names+=("${pair%%=*}")
done

app="${TETITUTS_DEV_HOME:-$HOME/Applications/Tetituts-dev}/Tetituts.app"
[[ -d "$app" ]] || { echo "No installed bundle: $app (run install-dev.sh first)" >&2; exit 2; }

shown="open -n"
for n in ${env_names[@]+"${env_names[@]}"}; do shown+=" --env $n=<redacted>"; done
shown+=" $app --args --profile $profile --port $port"
echo "$shown"
exec open -n ${env_args[@]+"${env_args[@]}"} "$app" --args --profile "$profile" --port "$port"
