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
rm -f "$data/icons/hicolor/scalable/apps/justice.svg"
for size in 16 22 24 32; do
  rm -f "$data/icons/hicolor/${size}x${size}/apps/justice.png"
done
# The .jstc file type and its default app.
rm -f "$data/mime/packages/justice.xml"
if command -v update-mime-database >/dev/null && [[ -d "$data/mime" ]]; then
  update-mime-database "$data/mime" >/dev/null
fi
if command -v update-desktop-database >/dev/null && [[ -d "$data/applications" ]]; then
  update-desktop-database "$data/applications" >/dev/null 2>&1 || true
fi
mimeapps="$config/mimeapps.list"
if [[ -f "$mimeapps" ]]; then
  sed -i '/^application\/x-justice-project=/d' "$mimeapps"
fi
if [[ -f "$hypr/hyprland.lua" ]] && grep -qF 'require("hypr.justice")' "$hypr/hyprland.lua"; then
  cp "$hypr/hyprland.lua" "$hypr/hyprland.lua.bak.$(date +%s)"
  # The require line and the marker comment above it.
  sed -i '/^-- Justice (added by its installer/d; /^require("hypr\.justice")$/d' "$hypr/hyprland.lua"
fi
if [[ -f "$hypr/hyprland.conf" ]] && grep -qF "source = $hypr/justice.conf" "$hypr/hyprland.conf"; then
  cp "$hypr/hyprland.conf" "$hypr/hyprland.conf.bak.$(date +%s)"
  sed --follow-symlinks -i '/^# Justice (added by its installer/d; \|^source = .*/justice\.conf$|d' "$hypr/hyprland.conf"
fi
rm -f "$hypr/justice.lua" "$hypr/justice.conf"
if command -v hyprctl >/dev/null && [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
  hyprctl reload >/dev/null
fi
echo "Justice uninstalled.${library:+ Your sample library is kept: $library}"
