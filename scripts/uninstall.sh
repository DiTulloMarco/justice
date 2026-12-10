#!/usr/bin/env bash
# Removes what scripts/install.sh installed. Projects and settings are kept.
set -euo pipefail

prefix="${PREFIX:-$HOME/.local}"
config="${XDG_CONFIG_HOME:-$HOME/.config}"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
hypr="$config/hypr"

# Asked before the binary goes: the library is the user's and stays.
library="$("$prefix/bin/justice" samples 2>/dev/null || true)"
rm -f "$prefix/bin/justice" "$data/applications/justice.desktop"
if [[ -f "$hypr/hyprland.lua" ]] && grep -qF 'require("hypr.justice")' "$hypr/hyprland.lua"; then
  cp "$hypr/hyprland.lua" "$hypr/hyprland.lua.bak.$(date +%s)"
  # The require line and the marker comment above it.
  sed -i '/^-- Justice (added by its installer/d; /^require("hypr\.justice")$/d' "$hypr/hyprland.lua"
fi
rm -f "$hypr/justice.lua"
if command -v hyprctl >/dev/null && [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
  hyprctl reload >/dev/null
fi
echo "Justice uninstalled.${library:+ Your sample library is kept: $library}"
