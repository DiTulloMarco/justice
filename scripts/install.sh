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
# A path with a space or another special character is quoted, as desktop entries ask.
program="$prefix/bin/justice"
if [[ "$program" == *[!A-Za-z0-9_./-]* ]]; then
  program="\"$(printf '%s' "$program" | sed 's/[\\"`$]/\\&/g; s/%/%%/g')\""
  # And once more for the entry's own escapes.
  program="${program//\\/\\\\}"
fi
while IFS= read -r line; do
  [[ "$line" != "Exec=justice "* ]] || line="Exec=$program ${line#Exec=justice }"
  printf '%s\n' "$line"
done < "$root/packaging/justice.desktop" > "$data/applications/justice.desktop"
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
running=""
if command -v hyprctl >/dev/null && [[ -n "${HYPRLAND_INSTANCE_SIGNATURE:-}" ]]; then
  running=1
fi

# What Hyprland says is wrong with its config, read again.
errors_now() {
  hyprctl reload >/dev/null
  sleep 0.3
  hyprctl configerrors | sed '/^[[:space:]]*$/d; /^no errors$/d'
}

# add_rules <config> <its line> <marker> <installed file> <file>...: installs the first file
# that Hyprland takes without an error it did not have before, and the config's line for it.
# With none, everything is put back. Without a running Hyprland the first is taken as it is.
add_rules() {
  local conf="$1" line="$2" mark="$3" target="$4" rules before="" backup="" had="" taken=""
  shift 4
  [[ -z "$running" ]] || before="$(errors_now)"
  if [[ -f "$target" ]]; then
    had="$(mktemp)"
    cp "$target" "$had"
  fi
  if ! grep -qxF "$line" "$conf"; then
    backup="$conf.bak.$(date +%s)"
    cp -p "$conf" "$backup"
    # Written through a link (dotfiles), not over it.
    printf '\n%s\n%s\n' "$mark" "$line" >> "$conf"
  fi
  for rules in "$@"; do
    install -Dm644 "$root/packaging/hyprland/$rules" "$target"
    if [[ -z "$running" || "$(errors_now)" == "$before" ]]; then
      taken=1
      break
    fi
    # A Hyprland that minds the title bar plugin's rule gets the file without it.
    if grep -q '^# hyprlang noerror true$' "$target"; then
      sed -i '/^# Nor the title bar/,/^# hyprlang noerror false$/d' "$target"
      if [[ "$(errors_now)" == "$before" ]]; then
        taken=1
        break
      fi
    fi
  done
  if [[ -z "$taken" ]]; then
    if [[ -n "$backup" ]]; then
      cat "$backup" > "$conf"
      rm -f "$backup"
    fi
    if [[ -n "$had" ]]; then cp "$had" "$target"; else rm -f "$target"; fi
    errors_now >/dev/null
    echo "This Hyprland takes none of Justice's window rules: nothing was changed."
  else
    echo "Installed the Hyprland window rules ($target)"
  fi
  [[ -z "$had" ]] || rm -f "$had"
}

if [[ -f "$hypr/hyprland.lua" ]]; then
  add_rules "$hypr/hyprland.lua" 'require("hypr.justice")' "$marker" \
    "$hypr/justice.lua" justice.lua
elif [[ -f "$hypr/hyprland.conf" ]]; then
  if [[ -n "$running" ]]; then
    # The words for rules changed in 0.53: the second file has the older ones.
    add_rules "$hypr/hyprland.conf" "source = $hypr/justice.conf" "${marker/--/#}" \
      "$hypr/justice.conf" justice.conf justice-old.conf
  else
    echo "Hyprland is not running: run this again in it for Justice's window rules."
  fi
  echo "Hyprland with hyprland.conf has no settings per window. To keep the pointer"
  echo "usable while playing notes, set cursor:hide_on_key_press and"
  echo "input:touchpad:disable_while_typing to false."
fi
