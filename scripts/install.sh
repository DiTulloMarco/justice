#!/usr/bin/env bash
# Installs Justice for the current user: the binary, its icon, a desktop entry that opens
# .jstc projects by default, the sample
# library folder (with the drum machine's sounds as a starter kit) and, on
# Hyprland, the window rules and focus integration (packaging/hyprland).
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

# The desktop entry (packaging/justice.desktop), pointing at this binary.
install -d "$data/applications"
sed "s|^Exec=justice |Exec=$prefix/bin/justice |" "$root/packaging/justice.desktop" \
  > "$data/applications/justice.desktop"
echo "Installed $data/applications/justice.desktop"

# The app icon, for launchers and the window.
install -Dm644 "$root/packaging/justice.svg" "$data/icons/hicolor/scalable/apps/justice.svg"
# A simpler drawing for small sizes.
for size in 16 22 24 32; do
  install -Dm644 "$root/packaging/icons/justice-$size.png" \
    "$data/icons/hicolor/${size}x${size}/apps/justice.png"
done
if command -v gtk-update-icon-cache >/dev/null && [[ -f "$data/icons/hicolor/index.theme" ]]; then
  gtk-update-icon-cache -q "$data/icons/hicolor" || true
fi
echo "Installed $data/icons/hicolor/scalable/apps/justice.svg"

# Project documents (.jstc) get their own file type, opened with Justice by default.
install -Dm644 "$root/packaging/justice.xml" "$data/mime/packages/justice.xml"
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

# Hyprland: the window rules (plug-in editors, the logo at the start). Lua configs
# (Omarchy) can also follow focus; hyprland.conf cannot change settings per window.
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
  # The window rules only, in the words this Hyprland knows (they changed in 0.53): each
  # file is tried, and taken back when Hyprland reports an error it did not have before.
  if command -v hyprctl >/dev/null && [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
    errors_now() {
      hyprctl reload >/dev/null
      sleep 0.3
      hyprctl configerrors | sed '/^[[:space:]]*$/d; /^no errors$/d'
    }
    conf="$hypr/hyprland.conf"
    line="source = $hypr/justice.conf"
    # Edits go through a link (dotfiles) to the file itself.
    keep="$(mktemp)"
    cp "$conf" "$keep"
    had_rules=""
    if [[ -f "$hypr/justice.conf" ]]; then
      had_rules="$(mktemp)"
      cp "$hypr/justice.conf" "$had_rules"
    fi
    before="$(errors_now)"
    added=""
    for rules in justice.conf justice-old.conf; do
      install -Dm644 "$root/packaging/hyprland/$rules" "$hypr/justice.conf"
      if ! grep -qxF "$line" "$conf"; then
        printf '\n%s\n%s\n' "${marker/--/#}" "$line" >> "$conf"
      fi
      if [[ "$(errors_now)" == "$before" ]]; then
        added=1
        break
      fi
    done
    if [[ -n "$added" ]]; then
      if ! cmp -s "$keep" "$conf"; then
        cp "$keep" "$conf.bak.$(date +%s)"
      fi
      echo "Installed the Hyprland window rules ($hypr/justice.conf)"
    else
      cat "$keep" > "$conf"
      if [[ -n "$had_rules" ]]; then
        cp "$had_rules" "$hypr/justice.conf"
      else
        rm -f "$hypr/justice.conf"
      fi
      errors_now >/dev/null
      echo "This Hyprland takes none of Justice's window rules: nothing was changed."
    fi
    rm -f "$keep" ${had_rules:+"$had_rules"}
  else
    echo "Hyprland is not running: run this again in it for Justice's window rules."
  fi
  echo "Hyprland with hyprland.conf has no settings per window. To keep the pointer"
  echo "usable while playing notes, set cursor:hide_on_key_press and"
  echo "input:touchpad:disable_while_typing to false."
fi
