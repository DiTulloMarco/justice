# ADR-0012: Ableton-style device chain for instruments, effects and plugins

- **Status:** Accepted
- **Date:** 2026-12-08
- **Deciders:** Marco Di Tullo, Justice contributors
- **Related:** ADR-0006, ADR-0008, ADR-0013

## Context

Justice aims to combine FL Studio's speed of use with Ableton Live's professional structure. How devices (instruments, effects, plugins) are presented and routed is where the two differ most:

- **Ableton Live:** every track has one serial chain, shown left to right in the bottom detail view. Native devices and plugins share the same card frame; a plugin card shows a configurable subset of parameters and opens its own editor in a floating window. Racks group chains in parallel.
- **FL Studio:** instruments live in the Channel Rack; effects live on Mixer inserts, which channels are routed to. Two places to look, plus routing by insert number.

ADR-0006 already says a plugin wrapper implements the same `Device` trait as built-ins. This ADR decides how devices are organized and shown.

## Decision

1. **One serial chain per track**, in signal order: an optional instrument, then zero or more audio effects, ending at the track's mixer channel (volume, pan, sends).
2. **The chain is shown in the bottom dock** ("Devices"), for the selected track, left to right. The mixer is the other dock view.
3. **Every device is a card with the same frame:** title bar (on/off, name, kind), then parameter sections. Built-ins draw their own parameter layout; hosted plugins (CLAP first, ADR-0006) get a generic card showing the parameters the user picks (Ableton's "configure"), and their own editor opens in a separate floating window.
4. **Adding devices:** drag from the browser onto the chain, or double-click a browser item to append it to the selected track. The empty slot at the end of the chain always shows where the next device goes.
5. **Racks (parallel chains) are deferred** past v1, but the model keeps a chain as a list so a rack can later be a device that contains chains.
6. **Model:** `Track` gains `devices: Vec<Device>`, replacing the single `instrument` field in a schema migration when the first effect lands (M6). `Device` is a tagged enum (`builtin` variants, then `clap { id, state, parameters }`) with a stable `DeviceId`. The reserved `DeviceSlot` type is folded into it.

## Consequences

Positive:

- One place to look for everything that shapes a track's sound, as in Ableton.
- Built-in and plugin devices look and behave the same, so the plugin milestone is mostly hosting work, not UI work.
- Signal flow is visible: left to right is the audio path.

Negative:

- FL users who route several channels into one mixer insert must use buses (group tracks) instead.
- The dock shows one track at a time; comparing chains means switching tracks.
- A schema migration is needed when `instrument` becomes `devices`.

## Alternatives considered

- **FL-style channel rack plus mixer inserts:** fast for beat-making but splits a sound across two views and adds insert routing.
- **Inspector panel on the right:** common in Logic/Bitwig, but devices are wide; a horizontal dock uses the space better.
- **Plugin editors embedded in the card:** CLAP editors are separate native windows on Linux; embedding is fragile across X11 and Wayland.
