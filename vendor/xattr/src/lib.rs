//! Compatibility shim for `xattr` 0.2.
//!
//! `zed-async-tar`, pulled in by GPUI's HTTP client, depends on `xattr` 0.2.3. That release no
//! longer compiles against modern `libc`, which removed the Linux `ENOATTR` constant. The 0.2 and
//! 1.x APIs are compatible for the functions used here, so this crate forwards the whole 1.x API
//! under the 0.2 package version.

pub use xattr_impl::*;
