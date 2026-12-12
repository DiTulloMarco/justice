//! A CLAP plugin's own editor, in a window of its own.
//!
//! Plugins that embed draw into a [`X11Window`] Justice opens, sized as they ask. Plugins
//! that only do floating windows open their own.

use crate::PluginError;
use crate::window::{EditorEvent, X11Window};
use clack_extensions::gui::{
    GuiApiType, GuiConfiguration, GuiSize, PluginGui, Window as ClapWindow,
};
use clack_host::prelude::PluginMainThreadHandle;

/// An open editor.
pub struct Editor {
    gui: PluginGui,
    window: Option<X11Window>,
    can_resize: bool,
}

impl Editor {
    /// Whether the plugin has an editor Justice can show.
    pub fn is_supported(gui: &PluginGui, plugin: &mut PluginMainThreadHandle<'_>) -> bool {
        [false, true].into_iter().any(|is_floating| {
            gui.is_api_supported(
                plugin,
                GuiConfiguration {
                    api_type: GuiApiType::X11,
                    is_floating,
                },
            )
        })
    }

    /// Opens the plugin's editor, titled `title`.
    pub fn open(
        gui: PluginGui,
        plugin: &mut PluginMainThreadHandle<'_>,
        title: &str,
    ) -> Result<Self, PluginError> {
        let embedded = GuiConfiguration {
            api_type: GuiApiType::X11,
            is_floating: false,
        };
        if !gui.is_api_supported(plugin, embedded) {
            let floating = GuiConfiguration {
                is_floating: true,
                ..embedded
            };
            if !gui.is_api_supported(plugin, floating) {
                return Err(PluginError::Editor("no X11 editor".into()));
            }
            gui.create(plugin, floating)
                .map_err(|error| PluginError::Editor(error.to_string()))?;
            if let Ok(title) = std::ffi::CString::new(title) {
                gui.suggest_title(plugin, &title);
            }
            gui.show(plugin)
                .map_err(|error| PluginError::Editor(error.to_string()))?;
            return Ok(Self {
                gui,
                window: None,
                can_resize: false,
            });
        }

        gui.create(plugin, embedded)
            .map_err(|error| PluginError::Editor(error.to_string()))?;
        let can_resize = gui.can_resize(plugin);
        let size = gui.get_size(plugin).unwrap_or(GuiSize {
            width: 800,
            height: 600,
        });
        let window = match X11Window::open(title, size.width, size.height, can_resize) {
            Ok(window) => window,
            Err(error) => {
                gui.destroy(plugin);
                return Err(error);
            }
        };
        let handle = ClapWindow::from_x11_handle(std::ffi::c_ulong::from(window.id()));
        // SAFETY: the window stays alive until `close`, which destroys the plugin's editor
        // before the window.
        #[allow(unsafe_code)]
        let parented = unsafe { gui.set_parent(plugin, handle) };
        if let Err(error) = parented {
            gui.destroy(plugin);
            return Err(PluginError::Editor(error.to_string()));
        }
        // Some plugins show nothing until asked to; others refuse: both are fine.
        let _ = gui.show(plugin);
        Ok(Self {
            gui,
            window: Some(window),
            can_resize,
        })
    }

    /// Reads the window's events.
    pub fn poll(&mut self) -> EditorEvent {
        self.window
            .as_mut()
            .map_or(EditorEvent::None, X11Window::poll)
    }

    /// The user resized the window: tells the plugin, and sets the window to the size it
    /// settled on when that differs.
    pub fn user_resized(
        &mut self,
        plugin: &mut PluginMainThreadHandle<'_>,
        width: u32,
        height: u32,
    ) {
        if !self.can_resize {
            if let Some(size) = self.gui.get_size(plugin) {
                self.plugin_resized(size);
            }
            return;
        }
        let wanted = GuiSize { width, height };
        let size = self.gui.adjust_size(plugin, wanted).unwrap_or(wanted);
        let _ = self.gui.set_size(plugin, size);
        if (size.width, size.height) != (width, height) {
            self.plugin_resized(size);
        }
    }

    /// The plugin asked for another size.
    pub fn plugin_resized(&mut self, size: GuiSize) {
        if let Some(window) = &mut self.window {
            window.set_size(size.width, size.height);
        }
    }

    /// Raises the window, for a second click on "Open editor".
    pub fn raise(&self, plugin: &mut PluginMainThreadHandle<'_>) {
        match &self.window {
            Some(window) => window.raise(),
            None => {
                let _ = self.gui.show(plugin);
            }
        }
    }

    /// Takes the editor off the screen; `raise` brings it back.
    pub fn hide(&self, plugin: &mut PluginMainThreadHandle<'_>) {
        match &self.window {
            Some(window) => window.hide(),
            None => {
                let _ = self.gui.hide(plugin);
            }
        }
    }

    /// Closes the editor: the plugin's first, then the window.
    pub fn close(self, plugin: &mut PluginMainThreadHandle<'_>) {
        self.gui.destroy(plugin);
        drop(self.window);
    }
}
