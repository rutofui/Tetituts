# Citra uji X11 (WS-71, Q-1): Rust + Xvfb. Dipakai oleh jalankan.sh di direktori ini.
# Dipin (tag versi + digest indeks multi-arsitektur) supaya build ulang memakai Rust yang sama.
FROM rust:1.100.0-slim@sha256:24516ae4487ab804e3db145c93f7240e58e225587ab9b7c62ea31a218727bf67
RUN apt-get update && apt-get install -y --no-install-recommends xvfb dbus pkg-config libgtk-3-dev && rm -rf /var/lib/apt/lists/*
