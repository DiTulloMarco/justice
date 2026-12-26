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
# take_out <config> <its line>: without the installer's line, the comment above it and the
# empty line above that; written through a link (dotfiles), not over it.
take_out() {
  local conf="$1" line="$2" rest
  if [[ -f "$conf" ]] && grep -qxF "$line" "$conf"; then
    cp -p "$conf" "$conf.bak.$(date +%s)"
    rest="$(mktemp)"
    LINE="$line" awk '
      function flush() { if (held) print ""; held = 0 }
      $0 == ENVIRON["LINE"] { next }
      /^(--|#) Justice \(added by its installer/ { held = 0; next }
      { flush() }
      $0 == "" { held = 1; next }
      { print }
      END { flush() }
    ' "$conf" > "$rest"
    cat "$rest" > "$conf"
    rm -f "$rest"
  fi
}
take_out "$hypr/hyprland.lua" 'require("hypr.justice")'
take_out "$hypr/hyprland.conf" "source = $hypr/justice.conf"
rm -f "$hypr/justice.lua" "$hypr/justice.conf"
if command -v hyprctl >/dev/null && [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
  hyprctl reload >/dev/null
fi
echo "Justice uninstalled.${library:+ Your sample library is kept: $library}"
