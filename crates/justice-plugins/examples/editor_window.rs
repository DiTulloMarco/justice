//! Opens an empty plug-in editor window for a few seconds, to see where the window manager
//! places it: `cargo run -p justice-plugins --example editor_window [seconds]`.
fn main() {
    let seconds: u64 = std::env::args()
        .nth(1)
        .and_then(|arg| arg.parse().ok())
        .unwrap_or(4);
    let mut window =
        justice_plugins::window::X11Window::open("Editor window test", 800, 500, false)
            .expect("an X11 display");
    let end = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while std::time::Instant::now() < end {
        let _ = window.poll();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
