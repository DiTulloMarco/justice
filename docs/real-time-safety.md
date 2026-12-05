# Real-time safety

The audio callback is the most fragile part of a DAW. A single allocation, lock or syscall can cause a dropout that the user hears immediately. Justice treats real-time safety as a hard invariant.

This document defines the rules. They apply to `justice-engine`, the audio callback in `justice-audio`, and any code reachable from them.

## The rules

### 1. No allocation or deallocation

Forbidden in the callback:

- `Vec::push`, `Vec::with_capacity`, `Box::new`, `String` creation or formatting
- `clone()` on heap-owning types
- `collect()`, `to_vec()`, `to_string()`
- Growing a `HashMap` or `BTreeMap`
- `Arc::new`, `Rc::new`
- Any `format!` or `println!`

Allowed:

- Writing into buffers allocated before the stream starts
- Fixed-size arrays and preallocated `Vec`s with a known bound
- `Copy` types and stack values

### 2. No locks

Forbidden:

- `Mutex`, `RwLock`, `Condvar`
- `thread::spawn`, `join`, `sleep`, `yield_now`
- `mpsc` channels
- Blocking I/O of any kind

Allowed:

- SPSC ring buffers with preallocated capacity (`rtrb`)
- Atomic loads/stores with `Relaxed` or `Acquire`/`Release` where needed
- Immutable snapshots passed by pointer, freed on a non-real-time thread

### 3. No syscalls

Forbidden:

- File, network, audio device or MIDI device access
- Logging (`tracing`, `log`, `eprintln!`)
- Time queries that may allocate or lock (`SystemTime` is usually fine, but avoid it in hot paths)
- `std::env`, locale, DNS, dynamic loading

### 4. No unbounded work

Every callback has a deadline. The engine must process a bounded number of events per block. If a command queue is full, drop or defer; never loop until space is available. Voice allocation is O(polyphony), not O(project size).

### 5. No panics

The callback must not panic. Indexing is checked or proven; `unwrap`/`expect` are forbidden on data that can be malformed. Use `get()` and explicit fallbacks. Debug assertions are allowed only when they cannot fire in valid states.

### 6. No NaN or infinity

A NaN propagates through the graph and can silence or damage a session. Feedback paths use a denormal guard. Debug builds assert finite samples at the master. If a device produces a NaN, replace it with silence and count the event.

### 7. No hidden allocation in libraries

Third-party code called from the callback must be audited. `cpal` callbacks, `midir` callbacks and plugin `process` functions are part of the real-time path. If a library allocates internally, it must be wrapped or avoided.

## Patterns

### Preallocate at prepare time

```rust
struct Track {
    voices: Vec<Voice>, // allocated at load / device start
    scratch: Vec<f32>,  // fixed capacity
}

impl Track {
    fn prepare(&mut self, max_block: usize) {
        self.scratch.resize(max_block, 0.0);
    }

    fn process(&mut self, out: &mut [f32]) {
        // no allocation here
    }
}
```

### Command queue

The UI sends compact commands through a preallocated SPSC ring. The engine drains a bounded number per block:

```rust
for _ in 0..MAX_COMMANDS_PER_BLOCK {
    match command_rx.pop() {
        Ok(command) => apply(command),
        Err(_) => break,
    }
}
```

Structural changes (adding a track, changing the graph) are prepared off-thread and swapped in as an immutable snapshot at a block boundary. The old graph is returned to a garbage queue and freed on a non-real-time thread.

### Telemetry

The engine writes meters and transport state into a preallocated ring. The UI drains it on its own thread. Never share a `Mutex<Meters>`.

### Denormals

```rust
#[inline]
fn flush_denormal(x: f32) -> f32 {
    if x.abs() < 1.0e-25 { 0.0 } else { x }
}
```

Use it in filter and reverb feedback paths. Do not apply it to the dry signal.

## Review checklist

Before merging anything that touches the engine:

- [ ] No `Vec` growth, `Box`, `String`, `format!` or `clone` in the callback path
- [ ] No `Mutex`, `RwLock`, channel or blocking call
- [ ] No file, network, logging or device access
- [ ] Bounded loops and bounded command processing
- [ ] No `unwrap`/`expect` on user or device data
- [ ] Buffers are allocated in `prepare`, not `process`
- [ ] Denormal guards in feedback paths
- [ ] Debug assertion for finite output
- [ ] A test or benchmark exercises the new path
- [ ] The change is documented in the PR if it affects latency or PDC

## Testing real-time behavior

Unit tests cannot prove the absence of allocations. Use a combination of:

- Code review against this checklist
- `#[global_allocator]` instrumentation in a test binary that counts allocations during a render block
- Stress tests with a full command queue and maximum polyphony
- Long-running playback tests with xrun counting
- `perf` and `cargo flamegraph` on the audio thread

A future `justice-rt-check` test crate will provide an allocation-counting harness. Until then, reviewers must be explicit about the real-time path.
