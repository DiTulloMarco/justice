-- Justice: Hyprland integration, installed by `make install` (scripts/install.sh).
-- Remove with `make uninstall`, or delete this file and its require() line in
-- hyprland.lua.
--
-- Justice plays notes from the computer keyboard, so two settings that help
-- when typing get in the way while it has focus:
--   cursor.hide_on_key_press              hides the pointer on every note
--   input.touchpad.disable_while_typing   freezes the touchpad while keys are held
-- Both are turned off while a Justice window is focused, and the configured
-- values come back as soon as focus moves elsewhere.
--
-- Plug-in editors (X11 windows of class "justice-plugin") open floating and
-- centred, inside the area the bar leaves free, instead of at the top-left
-- corner under the bar.

hl.window_rule({ match = { class = "^justice-plugin$" }, float = true, center = true })

-- The logo while Justice starts: only the logo, with no frame, blur or shadow.
hl.window_rule({
  match = { class = "^justice-splash$" },
  float = true, center = true, border_size = 0, no_blur = true, no_shadow = true,
  opacity = "1.0 override 1.0 override",
})
-- Nor the title bar that the hyprbars plugin (Omarchy's title bars) gives floating windows.
if hl.plugin and hl.plugin.hyprbars then
  hl.window_rule({ match = { class = "^justice-splash$" }, ["hyprbars:no_bar"] = true })
end

local settings = {
  { path = "cursor.hide_on_key_press", set = function(on) hl.config({ cursor = { hide_on_key_press = on } }) end },
  {
    path = "input.touchpad.disable_while_typing",
    set = function(on) hl.config({ input = { touchpad = { disable_while_typing = on } } }) end,
  },
}

-- The values the config set, kept while Justice has focus; nil otherwise.
local saved = nil

local function follow_focus(window)
  local class = window ~= nil and (window.class or "") or ""
  local in_justice = class == "justice" or class == "justice-plugin"

  if in_justice and saved == nil then
    saved = {}
    for index, setting in ipairs(settings) do
      saved[index] = hl.get_config(setting.path)
      if saved[index] then
        setting.set(false)
      end
    end
  elseif not in_justice and saved ~= nil then
    for index, setting in ipairs(settings) do
      if saved[index] then
        setting.set(true)
      end
    end
    saved = nil
  end
end

hl.on("window.active", follow_focus)

-- A reload applies the configured values again, even with Justice focused.
hl.on("config.reloaded", function()
  saved = nil
  follow_focus(hl.get_active_window())
end)
