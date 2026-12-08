# Contributing to Justice

Thanks for your interest. Justice is an ambitious project: a Linux-first DAW with a real-time Rust engine and a GPUI interface. Contributions of code, tests, documentation, design and bug reports are welcome.

## Before you start

- Read [docs/vision.md](docs/vision.md), [docs/architecture.md](docs/architecture.md) and [docs/real-time-safety.md](docs/real-time-safety.md).
- For anything that changes architecture, the project format or a public API, open an issue or a discussion first.
- For engine changes, state explicitly which parts run on the audio thread.
- For UI changes, follow [docs/gpui.md](docs/gpui.md): the frame budget and the rules that keep the interface smooth.
- By contributing, you agree to license your contribution under MIT OR Apache-2.0.

## Development setup

Requirements:

- Linux (Wayland or X11)
- Rust 1.95 (the toolchain file pins it)
- A C linker and `pkg-config`

System packages (Arch):

```bash
sudo pacman -S --needed base-devel clang cmake pkg-config \
  alsa-lib pipewire pipewire-jack jack2 \
  wayland wayland-protocols libxkbcommon \
  libxcb libxcb-render-util fontconfig freetype2 vulkan-icd-loader vulkan-headers
```

Debian/Ubuntu equivalents:

```bash
sudo apt-get install build-essential clang cmake pkg-config \
  libasound2-dev libjack-jackd2-dev \
  libwayland-dev wayland-protocols libxkbcommon-dev libxkbcommon-x11-dev \
  libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
  libfontconfig1-dev libfreetype6-dev libvulkan-dev
```

Build and test:

```bash
cargo build
cargo test --workspace
make ci
```

> **Note:** the root `Cargo.toml` patches `xattr` 0.2 to `vendor/xattr`, a thin shim over
> `xattr` 1.x. GPUI's HTTP client pulls in `zed-async-tar`, whose pinned `xattr` 0.2.3 no
> longer compiles against modern `libc`. See [`vendor/xattr/README.md`](vendor/xattr/README.md).

## Workflow

1. Fork the repository and create a topic branch from `main`.
2. Keep commits focused. Use [Conventional Commits](https://www.conventionalcommits.org/):
   - `feat(engine): add polyphonic voice stealing`
   - `fix(project): reject path traversal in audio clips`
   - `docs(roadmap): mark plug-in hosting as done`
   - `test(dsp): cover filter stability at high resonance`
   - `chore(ci): cache cargo registry`
3. Add or update tests.
4. Run `make ci`.
5. Open a pull request with a clear description, screenshots for UI changes, and a note on real-time impact.

### Branch names

`feat/<short-name>`, `fix/<short-name>`, `docs/<short-name>`, `chore/<short-name>`.

### Pull request checklist

- [ ] `make ci` passes
- [ ] Tests cover the change
- [ ] Real-time paths follow the safety checklist
- [ ] UI changes follow the [GPUI checklist](docs/gpui.md#checklist-for-review)
- [ ] Project format changes include a migration and a fixture
- [ ] Public APIs are documented where behavior is non-obvious
- [ ] The roadmap or the design documents are updated if a decision changed
- [ ] No unrelated reformatting

## Code style

- Rust 2024, `rustfmt` defaults with a 100-column width.
- Prefer explicit types at module boundaries; use inference locally.
- Libraries return typed errors (`thiserror`); the app uses `anyhow`.
- No `unsafe`. The workspace forbids it. If a dependency requires it, isolate and document it.
- No `unwrap`/`expect` on user input, file data or device data. Tests may use them.
- Keep the audio thread free of allocation, locks, I/O and logging.
- Keep UI frames cheap: cached regions, one element per repeated control, no paths ([docs/gpui.md](docs/gpui.md)).
- Comments explain *why*, not *what*. Link to the relevant document or issue for non-obvious decisions.

## Documentation language

Code, comments, commit messages, issues and documentation are in **English**, so the project is usable by an international community. Conversation with the maintainer may be in Italian.

## Agent-assisted development

Agents are welcome to contribute, but the same rules apply. An agent-authored change must:

- Include the tests it claims
- Not invent APIs or dependencies without checking they exist
- Respect the real-time safety rules
- Keep the project format and docs in sync
- Be reviewable: small commits, clear messages, no generated noise

## Reporting bugs

Use the issue templates. Include:

- Distribution, kernel, session type (Wayland/X11), desktop
- Audio server and version (PipeWire/JACK/ALSA)
- Device, sample rate and buffer size
- Steps to reproduce, expected and actual behavior
- Logs, a minimal project if possible, and whether it happens offline

For crashes, attach a backtrace and the core dump if available.

## Security

See [SECURITY.md](SECURITY.md). Do not open a public issue for a vulnerability.
