#!/bin/sh
# Uji adaptor X11 di Xvfb lewat Docker. Semua tes paket (murni + ber-`#[ignore]` yang butuh server X)
# dijalankan dengan `--include-ignored` di Linux; DISPLAY menunjuk Xvfb di dalam wadah.
# Di mesin orchestrator SELALU lewat ~/.claude/skills/orchestrator/jalankan-aman.sh. Bila helper
# kredensial Docker (credsStore) tidak ada, arahkan DOCKER_CONFIG ke salinan config tanpa credsStore.
#   jalankan.sh build                 # bangun citra (sekali)
#   jalankan.sh volume                # cetak nama volume target pohon ini
#   jalankan.sh [filter-tes]          # cargo test --include-ignored di Xvfb
set -eu
DOCKER=${DOCKER:-docker}
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)
img=tetituts-xvfb:3
# Volume target per pohon sumber: cargo menilai kesegaran dari mtime, jadi pohon lain (mis. salinan mutasi)
# yang berbagi volume bisa membuat hasil basi. Volume baru dibenihi dari volume bersama lama (hanya
# dependensi; sidik jari crate tetituts* dibuang supaya selalu dikompilasi dari pohon ini).
vol=tetituts-xvfb-target-$(printf %s "$root" | cksum | cut -d' ' -f1)
if [ "${1:-}" = build ]; then
  exec "$DOCKER" build -t "$img" "$here"
fi
if [ "${1:-}" = volume ]; then echo "$vol"; exit 0; fi
if ! "$DOCKER" volume inspect "$vol" >/dev/null 2>&1; then
  "$DOCKER" volume create "$vol" >/dev/null
  if "$DOCKER" volume inspect tetituts-xvfb-target >/dev/null 2>&1; then
    "$DOCKER" run --rm -v tetituts-xvfb-target:/a:ro -v "$vol":/b "$img" \
      sh -c 'cp -a /a/. /b/ && rm -rf /b/debug/build/tetituts* /b/debug/incremental/*'
  fi
fi
exec "$DOCKER" run --rm \
  -v "$root":/src -w /src \
  -v "$vol":/target -e CARGO_TARGET_DIR=/target \
  -v tetituts-xvfb-registry:/usr/local/cargo/registry \
  "$img" sh -c '
    # -noreset: tanpa ini Xvfb mereset saat klien terakhir putus dan memutus koneksi yang sedang datang.
    Xvfb :99 -noreset -screen 0 1920x1080x24 >/tmp/xvfb.log 2>&1 &
    for i in 1 2 3 4 5 6 7 8 9 10; do [ -e /tmp/.X11-unix/X99 ] && break; sleep 0.5; done
    DISPLAY=:99 XDG_SESSION_TYPE=x11 GDK_BACKEND=x11 NO_AT_BRIDGE=1 exec cargo test --locked --manifest-path platform/linux/Cargo.toml --all-features --lib -- --include-ignored --test-threads=1 "$@"
  ' sh "$@"
