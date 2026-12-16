#!/usr/bin/env bash
# System libraries GPUI needs to build and link on Ubuntu 24.04
# (taken from GPUI Kit's script/install-linux.sh, minus the webview packages).
set -euo pipefail

sudo apt-get update
sudo apt-get install -y --no-install-recommends \
  clang \
  libfontconfig-dev \
  libwayland-dev \
  libxkbcommon-x11-dev \
  libx11-xcb-dev \
  libzstd-dev \
  libvulkan1
