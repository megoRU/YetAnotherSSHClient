#!/usr/bin/env bash
set -euo pipefail
sudo apt-get update
sudo apt-get install -y build-essential pkg-config cmake clang libssl-dev libxkbcommon-x11-dev \
  libxcb-xkb-dev libgtk-3-dev libwayland-dev libvulkan-dev libfontconfig1-dev libx11-xcb-dev \
  libasound2-dev libxkbcommon-dev libxi-dev libx11-dev libxcb1-dev rpm nasm jq libfuse2t64
