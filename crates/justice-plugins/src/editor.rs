//! A plugin's own editor, in a window of its own.
//!
//! Linux plugins draw into an X11 window their host gives them (through XWayland on a
//! Wayland desktop). Justice opens one per editor with its own X connection, sized as the
//! plugin asks, and hands it to the plugin. Plugins that only do floating windows open their
//! own.

use crate::PluginError;
use clack_extensions::gui::{
    GuiApiType, GuiConfiguration, GuiSize, PluginGui, Window as ClapWindow,
};
use clack_host::prelude::PluginMainThreadHandle;
use x11rb::connection::Connection;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
    WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// What happened to an editor window since the last poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    /// Nothing.
    None,
    /// The user closed it.
    Closed,
    /// The user resized it to this size.
    Resized(u32, u32),
}

struct X11Window {
    connection: RustConnection,
    window: u32,
    delete: u32,
    size: (u32, u32),
}

/// An open editor.
pub struct Editor {
    gui: PluginGui,
    window: Option<X11Window>,
    can_resize: bool,
}

fn x11_error(error: impl std::fmt::Display) -> PluginError {
    PluginError::Editor(format!("X11: {error}"))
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
        let window = match Self::create_window(title, size, can_resize) {
            Ok(window) => window,
            Err(error) => {
                gui.destroy(plugin);
                return Err(error);
            }
        };
        let handle = ClapWindow::from_x11_handle(std::ffi::c_ulong::from(window.window));
        // SAFETY: the window stays alive until `close`, which destroys the plugin's editor
        // before the window.
        #[allow(unsafe_code)]
        let parented = unsafe { gui.set_parent(plugin, handle) };
        if let Err(error) = parented {
            gui.destroy(plugin);
            let _ = window.connection.destroy_window(window.window);
            let _ = window.connection.flush();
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

    fn create_window(
        title: &str,
        size: GuiSize,
        can_resize: bool,
    ) -> Result<X11Window, PluginError> {
        let (connection, screen) = x11rb::connect(None).map_err(x11_error)?;
        let root = connection.setup().roots[screen].clone();
        let window = connection.generate_id().map_err(x11_error)?;
        let (width, height) = (size.width.max(1), size.height.max(1));
        connection
            .create_window(
                x11rb::COPY_DEPTH_FROM_PARENT,
                window,
                root.root,
                0,
                0,
                width as u16,
                height as u16,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    .background_pixel(root.black_pixel)
                    .event_mask(EventMask::STRUCTURE_NOTIFY),
            )
            .map_err(x11_error)?;
        let atom = |name: &str| -> Result<u32, PluginError> {
            Ok(connection
                .intern_atom(false, name.as_bytes())
                .map_err(x11_error)?
                .reply()
                .map_err(x11_error)?
                .atom)
        };
        let protocols = atom("WM_PROTOCOLS")?;
        let delete = atom("WM_DELETE_WINDOW")?;
        let utf8 = atom("UTF8_STRING")?;
        let net_name = atom("_NET_WM_NAME")?;
        let window_type = atom("_NET_WM_WINDOW_TYPE")?;
        let dialog = atom("_NET_WM_WINDOW_TYPE_DIALOG")?;
        let set = |property: u32, kind: u32, data: &[u8]| {
            connection
                .change_property8(PropMode::REPLACE, window, property, kind, data)
                .map_err(x11_error)
        };
        set(
            AtomEnum::WM_NAME.into(),
            AtomEnum::STRING.into(),
            title.as_bytes(),
        )?;
        set(net_name, utf8, title.as_bytes())?;
        set(
            AtomEnum::WM_CLASS.into(),
            AtomEnum::STRING.into(),
            b"justice-plugin\0Justice\0",
        )?;
        connection
            .change_property32(
                PropMode::REPLACE,
                window,
                protocols,
                AtomEnum::ATOM,
                &[delete],
            )
            .map_err(x11_error)?;
        // A dialog: window managers float it rather than tile it.
        connection
            .change_property32(
                PropMode::REPLACE,
                window,
                window_type,
                AtomEnum::ATOM,
                &[dialog],
            )
            .map_err(x11_error)?;
        if !can_resize {
            let mut hints = WmSizeHints::new();
            hints.min_size = Some((width as i32, height as i32));
            hints.max_size = Some((width as i32, height as i32));
            hints
                .set_normal_hints(&connection, window)
                .map_err(x11_error)?;
        }
        connection.map_window(window).map_err(x11_error)?;
        connection.flush().map_err(x11_error)?;
        Ok(X11Window {
            connection,
            window,
            delete,
            size: (width, height),
        })
    }

    /// Reads the window's events.
    pub fn poll(&mut self) -> EditorEvent {
        let Some(window) = &mut self.window else {
            return EditorEvent::None;
        };
        let mut result = EditorEvent::None;
        while let Ok(Some(event)) = window.connection.poll_for_event() {
            match event {
                Event::ClientMessage(message)
                    if message.window == window.window
                        && message.data.as_data32()[0] == window.delete =>
                {
                    return EditorEvent::Closed;
                }
                Event::ConfigureNotify(configure) if configure.window == window.window => {
                    let size = (u32::from(configure.width), u32::from(configure.height));
                    if size != window.size {
                        window.size = size;
                        result = EditorEvent::Resized(size.0, size.1);
                    }
                }
                Event::DestroyNotify(destroyed) if destroyed.window == window.window => {
                    return EditorEvent::Closed;
                }
                _ => {}
            }
        }
        result
    }

    /// The user resized the window: tells the plugin, and returns the size it settled on
    /// (the window is set to it when it differs).
    pub fn user_resized(
        &mut self,
        plugin: &mut PluginMainThreadHandle<'_>,
        width: u32,
        height: u32,
    ) {
        if !self.can_resize {
            if let Some(size) = self.gui.get_size(plugin) {
                self.set_window_size(size);
            }
            return;
        }
        let wanted = GuiSize { width, height };
        let size = self.gui.adjust_size(plugin, wanted).unwrap_or(wanted);
        let _ = self.gui.set_size(plugin, size);
        if (size.width, size.height) != (width, height) {
            self.set_window_size(size);
        }
    }

    /// The plugin asked for another size.
    pub fn plugin_resized(&mut self, size: GuiSize) {
        self.set_window_size(size);
    }

    fn set_window_size(&mut self, size: GuiSize) {
        let Some(window) = &mut self.window else {
            return;
        };
        let (width, height) = (size.width.max(1), size.height.max(1));
        window.size = (width, height);
        if !self.can_resize {
            let mut hints = WmSizeHints::new();
            hints.min_size = Some((width as i32, height as i32));
            hints.max_size = Some((width as i32, height as i32));
            let _ = hints.set_normal_hints(&window.connection, window.window);
        }
        let _ = window.connection.configure_window(
            window.window,
            &ConfigureWindowAux::new().width(width).height(height),
        );
        let _ = window.connection.flush();
    }

    /// Raises the window, for a second click on "Edit".
    pub fn raise(&self, plugin: &mut PluginMainThreadHandle<'_>) {
        match &self.window {
            Some(window) => {
                let _ = window.connection.map_window(window.window);
                let _ = window.connection.configure_window(
                    window.window,
                    &ConfigureWindowAux::new()
                        .stack_mode(x11rb::protocol::xproto::StackMode::ABOVE),
                );
                let _ = window.connection.flush();
            }
            None => {
                let _ = self.gui.show(plugin);
            }
        }
    }

    /// Closes the editor: the plugin's first, then the window.
    pub fn close(self, plugin: &mut PluginMainThreadHandle<'_>) {
        self.gui.destroy(plugin);
        if let Some(window) = self.window {
            let _ = window.connection.destroy_window(window.window);
            let _ = window.connection.flush();
        }
    }
}
