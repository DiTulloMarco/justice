#!/usr/bin/env bash
# Installs Justice for the current user: the binary, its icon, a desktop entry that opens
# .jstc projects by default, the sample
# library folder (with the drum machine's sounds as a starter kit) and, on
# Hyprland with a Lua config, the focus integration (packaging/hyprland).
# Usage: scripts/install.sh [--no-build]   (PREFIX defaults to ~/.local)
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
prefix="${PREFIX:-$HOME/.local}"
config="${XDG_CONFIG_HOME:-$HOME/.config}"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
marker='-- Justice (added by its installer; `make uninstall` removes it)'

if [[ "${1:-}" != "--no-build" ]]; then
  cargo build --release -p justice-app --manifest-path "$root/Cargo.toml"
fi

install -Dm755 "$root/target/release/justice" "$prefix/bin/justice"
echo "Installed $prefix/bin/justice"

install -d "$data/applications"
cat > "$data/applications/justice.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Justice
Comment=Digital audio workstation
Exec=$prefix/bin/justice ui %f
Terminal=false
Categories=AudioVideo;Audio;Music;
MimeType=application/x-justice-project;
StartupWMClass=justice
Icon=justice
DESKTOP
echo "Installed $data/applications/justice.desktop"

# The app icon, for launchers and the window.
install -Dm644 "$root/packaging/justice.svg" "$data/icons/hicolor/scalable/apps/justice.svg"
if command -v gtk-update-icon-cache >/dev/null && [[ -f "$data/icons/hicolor/index.theme" ]]; then
  gtk-update-icon-cache -q "$data/icons/hicolor" || true
fi
echo "Installed $data/icons/hicolor/scalable/apps/justice.svg"

# Project documents (.jstc) get their own file type, opened with Justice by default.
install -d "$data/mime/packages"
cat > "$data/mime/packages/justice.xml" <<'MIME'
<?xml version="1.0" encoding="UTF-8"?>
<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">
  <mime-type type="application/x-justice-project">
    <comment>Justice project</comment>
    <sub-class-of type="application/json"/>
    <glob pattern="*.jstc" weight="80"/>
  </mime-type>
</mime-info>
MIME
if command -v update-mime-database >/dev/null; then
  update-mime-database "$data/mime" >/dev/null
fi
if command -v update-desktop-database >/dev/null; then
  update-desktop-database "$data/applications" >/dev/null 2>&1 || true
fi
# xdg-mime writes mimeapps.list in the config folder, which must exist.
install -d "$config"
if command -v xdg-mime >/dev/null \
  && xdg-mime default justice.desktop application/x-justice-project 2>/dev/null; then
  echo "Set Justice as the default app for .jstc projects"
else
  echo "Could not set Justice as the default app for .jstc projects (xdg-mime failed)"
fi

# The sample library: every sample the browser lists lives here. The starter kit
# is written once; files added by the user are never touched.
library="$("$prefix/bin/justice" samples)"
install -d "$library"
if [[ ! -d "$library/Justice Kit" ]]; then
  "$prefix/bin/justice" kit "$library/Justice Kit" >/dev/null
fi
echo "Sample library: $library (put WAV, FLAC, MP3, OGG, M4A or AIFF files here)"

# Hyprland: Lua configs (Hyprland 0.5x, Omarchy) can follow focus; the older
# hyprland.conf format cannot change settings per window, so it is left alone.
hypr="$config/hypr"
if [[ -f "$hypr/hyprland.lua" ]]; then
  install -Dm644 "$root/packaging/hyprland/justice.lua" "$hypr/justice.lua"
  if ! grep -qF 'require("hypr.justice")' "$hypr/hyprland.lua"; then
    cp "$hypr/hyprland.lua" "$hypr/hyprland.lua.bak.$(date +%s)"
    printf '\n%s\nrequire("hypr.justice")\n' "$marker" >> "$hypr/hyprland.lua"
  fi
  echo "Installed the Hyprland integration ($hypr/justice.lua)"
  if command -v hyprctl >/dev/null && [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
    hyprctl reload >/dev/null
    errors="$(hyprctl configerrors)"
    if [[ -n "${errors//[[:space:]]/}" ]]; then
      echo "Hyprland reports config errors:" >&2
      echo "$errors" >&2
      exit 1
    fi
  fi
elif [[ -f "$hypr/hyprland.conf" ]]; then
  echo "Hyprland with hyprland.conf: no per-window integration. To keep the pointer"
  echo "usable while playing notes, set cursor:hide_on_key_press and"
  echo "input:touchpad:disable_while_typing to false."
fi
