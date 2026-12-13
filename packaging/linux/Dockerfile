# Builds Geng-fi for Linux. Debian 12's glibc (2.36) keeps the binary
# working on most distributions from 2022 on.
FROM rust:1-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends \
    libasound2-dev pkg-config libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev \
    libgl1-mesa-dev && rm -rf /var/lib/apt/lists/*
