//! A window for a plugin's editor: an X11 window (through XWayland on a Wayland desktop)
//! with its own connection, that the plugin draws into as its parent.

use crate::PluginError;
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt as _, CreateWindowAux,
    EventMask, KeyButMask, PropMode, WindowClass,
};

/// Key presses and releases.
fn key_events() -> EventMask {
    EventMask::KEY_PRESS | EventMask::KEY_RELEASE
}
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

/// A key pressed or released in a plug-in's window, for Justice to act on as well: the
/// plug-in's window has the keyboard while it is focused, but play/stop and the computer
/// keyboard's notes should keep working.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ForwardedKey {
    /// GPUI's name for the key ("a", "space", "-", "left", "f1").
    pub key: String,
    /// Pressed (or repeated), else released.
    pub down: bool,
    /// An auto-repeat of a key already down.
    pub repeat: bool,
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub platform: bool,
}

/// Keys from every editor window, in order, until the UI takes them.
static FORWARDED: Mutex<Vec<ForwardedKey>> = Mutex::new(Vec::new());

/// Adds a key from a plug-in window in a helper process.
pub(crate) fn push_forwarded(key: ForwardedKey) {
    if let Ok(mut keys) = FORWARDED.lock() {
        keys.push(key);
    }
}

/// The keys pressed and released in plug-in windows since the last call.
pub fn take_forwarded_keys() -> Vec<ForwardedKey> {
    FORWARDED
        .lock()
        .map(|mut keys| std::mem::take(&mut *keys))
        .unwrap_or_default()
}

/// How often the plug-in's own windows inside the editor are looked for again.
const WATCH_EVERY: Duration = Duration::from_millis(300);

/// An editor's window.
pub struct X11Window {
    connection: RustConnection,
    window: u32,
    delete: u32,
    size: (u32, u32),
    can_resize: bool,
    /// Keysyms per keycode, from the server's keyboard mapping.
    keysyms: Vec<u32>,
    keysyms_per_code: usize,
    min_keycode: u8,
    /// Windows inside this one whose keys Justice also listens to (X11 lets several clients
    /// select key events on one window).
    watched: HashSet<u32>,
    /// Windows inside this one the plug-in does not take keys on: left alone, so their
    /// keys go on up to the window that does.
    passed: HashSet<u32>,
    /// Keys held down, by keycode: a press of a key already down is an auto-repeat.
    held: HashSet<u8>,
    /// Whether the window (or one inside it) has the keyboard focus; `None` until a focus
    /// event says.
    focused: Option<bool>,
    watched_at: Option<Instant>,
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
                    .event_mask(
                        EventMask::STRUCTURE_NOTIFY | EventMask::FOCUS_CHANGE | key_events(),
                    ),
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
        let mut this = Self {
            connection,
            window,
            delete,
            size: (width, height),
            can_resize,
            keysyms_per_code: 1,
            keysyms: Vec::new(),
            min_keycode: 0,
            watched: HashSet::new(),
            passed: HashSet::new(),
            held: HashSet::new(),
            focused: None,
            watched_at: None,
        };
        this.read_keymap();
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

    /// Reads the server's keycode-to-keysym table (again, after a layout change).
    fn read_keymap(&mut self) {
        let setup = self.connection.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        if let Ok(Ok(mapping)) = self
            .connection
            .get_keyboard_mapping(min, max - min + 1)
            .map(|cookie| cookie.reply())
        {
            self.min_keycode = min;
            self.keysyms_per_code = usize::from(mapping.keysyms_per_keycode).max(1);
            self.keysyms = mapping.keysyms;
        }
    }

    /// Listens to key events on the windows the plug-in made inside this one.
    fn watch_keys(&mut self) {
        if self.watched_at.is_some_and(|at| at.elapsed() < WATCH_EVERY) {
            return;
        }
        self.watched_at = Some(Instant::now());
        let mut pending = vec![self.window];
        let mut found = HashSet::new();
        while let Some(window) = pending.pop() {
            let Ok(Ok(tree)) = self
                .connection
                .query_tree(window)
                .map(|cookie| cookie.reply())
            else {
                continue;
            };
            for child in tree.children {
                found.insert(child);
                pending.push(child);
            }
        }
        self.watched.retain(|window| found.contains(window));
        self.passed.retain(|window| found.contains(window));
        for &child in &found {
            if self.watched.contains(&child) {
                continue;
            }
            // Only where the plug-in itself takes keys. A key goes to the window under
            // the pointer and on up its parents to the first one anyone listens on: a
            // listener on a window the plug-in leaves alone (a drawing surface over its
            // own window) would stop the key there, and the plug-in would never get it.
            let takes_keys = self
                .connection
                .get_window_attributes(child)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some_and(|attributes| {
                    u32::from(attributes.all_event_masks) & u32::from(EventMask::KEY_PRESS) != 0
                });
            if !takes_keys {
                self.passed.insert(child);
                continue;
            }
            self.passed.remove(&child);
            // The plug-in keeps its own selection; this adds Justice's.
            let _ = self.connection.change_window_attributes(
                child,
                &ChangeWindowAttributesAux::new().event_mask(key_events()),
            );
            self.watched.insert(child);
        }
        let _ = self.connection.flush();
    }

    /// GPUI's name for an X11 keycode, unshifted ("a", not "A"); `None` for modifier keys
    /// and keys Justice has no use for.
    fn key_name(&self, keycode: u8) -> Option<String> {
        let index = usize::from(keycode.checked_sub(self.min_keycode)?) * self.keysyms_per_code;
        let keysym = *self.keysyms.get(index)?;
        let name = match keysym {
            0x20 => "space",
            0x21..=0x7e => {
                let character = char::from_u32(keysym)?.to_ascii_lowercase();
                return Some(character.to_string());
            }
            0xff08 => "backspace",
            0xff09 => "tab",
            0xff0d | 0xff8d => "enter",
            0xff1b => "escape",
            0xff50 => "home",
            0xff51 => "left",
            0xff52 => "up",
            0xff53 => "right",
            0xff54 => "down",
            0xff55 => "pageup",
            0xff56 => "pagedown",
            0xff57 => "end",
            0xffff => "delete",
            0xffbe..=0xffc9 => return Some(format!("f{}", keysym - 0xffbe + 1)),
            _ => return None,
        };
        Some(name.to_owned())
    }

    fn forward(&self, keycode: u8, state: KeyButMask, down: bool, repeat: bool) {
        let Some(key) = self.key_name(keycode) else {
            return;
        };
        let key = ForwardedKey {
            key,
            down,
            repeat,
            shift: state.contains(KeyButMask::SHIFT),
            control: state.contains(KeyButMask::CONTROL),
            alt: state.contains(KeyButMask::MOD1),
            platform: state.contains(KeyButMask::MOD4),
        };
        if let Ok(mut keys) = FORWARDED.lock() {
            keys.push(key);
        }
    }

    /// Whether the user is working in the window: it has the focus, or no focus event came
    /// yet to say otherwise.
    #[must_use]
    pub fn in_use(&self) -> bool {
        self.focused != Some(false)
    }

    /// Reads the window's events.
    pub fn poll(&mut self) -> EditorEvent {
        self.watch_keys();
        let mut events = Vec::new();
        while let Ok(Some(event)) = self.connection.poll_for_event() {
            events.push(event);
        }
        let mut result = EditorEvent::None;
        let mut events = events.into_iter().peekable();
        while let Some(event) = events.next() {
            match event {
                // Auto-repeat comes as a release and a press at the same moment. XWayland
                // also sends that pair for a fresh press, so only a key already held
                // repeats.
                Event::KeyRelease(release) => {
                    let paired = matches!(
                        events.peek(),
                        Some(Event::KeyPress(press))
                            if press.detail == release.detail && press.time == release.time
                    );
                    if paired {
                        if let Some(Event::KeyPress(press)) = events.next() {
                            let repeat = !self.held.insert(press.detail);
                            self.forward(press.detail, press.state, true, repeat);
                        }
                    } else {
                        self.held.remove(&release.detail);
                        self.forward(release.detail, release.state, false, false);
                    }
                }
                Event::KeyPress(press) => {
                    let repeat = !self.held.insert(press.detail);
                    self.forward(press.detail, press.state, true, repeat);
                }
                Event::MappingNotify(_) => self.read_keymap(),
                // Keys let go elsewhere never come back as releases.
                Event::FocusIn(focus) if focus.event == self.window => {
                    self.focused = Some(true);
                }
                Event::FocusOut(focus) => {
                    self.held.clear();
                    // Focus moving to a window inside this one stays in it.
                    if focus.event == self.window
                        && focus.detail != x11rb::protocol::xproto::NotifyDetail::INFERIOR
                    {
                        self.focused = Some(false);
                    }
                }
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

    /// Takes the window off the screen, keeping the plug-in's editor in it.
    pub fn hide(&self) {
        let _ = self.connection.unmap_window(self.window);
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
