# `xattr` 0.2 compatibility shim

This directory exists only to keep GPUI building on current `libc` releases.

GPUI's HTTP client depends on `zed-async-tar`, which pins `xattr` 0.2.3. That release refers to
`libc::ENOATTR` on Linux, but `libc` 0.2.180 removed the constant because it is not part of glibc.
As a result, `xattr` 0.2.3 fails to compile with a modern toolchain.

The 0.2 and 1.x `xattr` APIs are compatible for the functions `zed-async-tar` uses, so the root
`Cargo.toml` contains:

```toml
[patch.crates-io]
xattr = { path = "vendor/xattr" }
```

The shim is a package named `xattr` at version `0.2.3` that re-exports `xattr` 1.x. It is excluded
from the workspace and is not published. Remove it once `zed-async-tar` (or GPUI) updates its
dependency.
