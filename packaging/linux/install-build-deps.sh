#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Installs what building and packaging yap as an AppImage needs on Ubuntu 24.04 (the CI runner): GPUI's X11,
# Wayland and font libraries, D-Bus for the keyring, jq and zip, and Xvfb with Mesa's software Vulkan for the
# smoke test.
set -euo pipefail
sudo apt-get update
sudo apt-get install -y --no-install-recommends pkg-config jq zip xvfb mesa-vulkan-drivers \
    libxkbcommon-dev libxkbcommon-x11-dev libx11-xcb-dev libxcb1-dev libwayland-dev \
    libfontconfig-dev libfreetype-dev libx11-dev libxext-dev libxrandr-dev libxcursor-dev libxi-dev libxss-dev \
    libxfixes-dev libxtst-dev libdbus-1-dev libegl-dev libgles-dev
