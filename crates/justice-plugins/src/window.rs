//! A window for a plugin's editor: an X11 window (through XWayland on a Wayland desktop)
//! with its own connection, that the plugin draws into as its parent.

use crate::PluginError;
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

fn x11_error(error: impl std::fmt::Display) -> PluginError {
    PluginError::Editor(format!("X11: {error}"))
}

/// An editor's window.
pub struct X11Window {
    connection: RustConnection,
    window: u32,
    delete: u32,
    size: (u32, u32),
    can_resize: bool,
}

impl X11Window {
    /// Opens a window titled `title`, `width` × `height`, fixed in size unless `can_resize`.
    pub fn open(
        title: &str,
        width: u32,
        height: u32,
        can_resize: bool,
    ) -> Result<Self, PluginError> {
        let (connection, screen) = x11rb::connect(None).map_err(x11_error)?;
        let root = connection.setup().roots[screen].clone();
        let window = connection.generate_id().map_err(x11_error)?;
        let (width, height) = (width.max(1), height.max(1));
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
            // Instance and class both "justice-plugin": window managers match plug-in
            // windows by it (Justice's Hyprland rule centres them).
            b"justice-plugin\0justice-plugin\0",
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
        let this = Self {
            connection,
            window,
            delete,
            size: (width, height),
            can_resize,
        };
        this.fix_size(width, height);
        this.connection.map_window(window).map_err(x11_error)?;
        this.connection.flush().map_err(x11_error)?;
        Ok(this)
    }

    /// The X11 id, for the plugin to draw into.
    #[must_use]
    pub fn id(&self) -> u32 {
        self.window
    }

    fn fix_size(&self, width: u32, height: u32) {
        if !self.can_resize {
            let mut hints = WmSizeHints::new();
            hints.min_size = Some((width as i32, height as i32));
            hints.max_size = Some((width as i32, height as i32));
            let _ = hints.set_normal_hints(&self.connection, self.window);
        }
    }

    /// Reads the window's events.
    pub fn poll(&mut self) -> EditorEvent {
        let mut result = EditorEvent::None;
        while let Ok(Some(event)) = self.connection.poll_for_event() {
            match event {
                Event::ClientMessage(message)
                    if message.window == self.window
                        && message.data.as_data32()[0] == self.delete =>
                {
                    return EditorEvent::Closed;
                }
                Event::ConfigureNotify(configure) if configure.window == self.window => {
                    let size = (u32::from(configure.width), u32::from(configure.height));
                    if size != self.size {
                        self.size = size;
                        result = EditorEvent::Resized(size.0, size.1);
                    }
                }
                Event::DestroyNotify(destroyed) if destroyed.window == self.window => {
                    return EditorEvent::Closed;
                }
                _ => {}
            }
        }
        result
    }

    /// Sets the window's size (the plugin asked for it, or would not take the user's).
    pub fn set_size(&mut self, width: u32, height: u32) {
        let (width, height) = (width.max(1), height.max(1));
        self.size = (width, height);
        self.fix_size(width, height);
        let _ = self.connection.configure_window(
            self.window,
            &ConfigureWindowAux::new().width(width).height(height),
        );
        let _ = self.connection.flush();
    }

    /// Raises the window, for a second click on "Open editor".
    pub fn raise(&self) {
        let _ = self.connection.map_window(self.window);
        let _ = self.connection.configure_window(
            self.window,
            &ConfigureWindowAux::new().stack_mode(x11rb::protocol::xproto::StackMode::ABOVE),
        );
        let _ = self.connection.flush();
    }
}

impl Drop for X11Window {
    fn drop(&mut self) {
        let _ = self.connection.destroy_window(self.window);
        let _ = self.connection.flush();
    }
}
