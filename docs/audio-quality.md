# Audio quality: known limitations

An audit of what limits Justice's sound today, made on 2026-12-12 by reading the engine
(`justice-engine`), the DSP (`justice-dsp`) and the plugin host (`justice-plugins`). Each item
says what is heard, why, and the planned fix. Items are ordered by how audible they are.
Tick an item here and in the [roadmap](roadmap.md) when it is solved, with a test that
fails without the fix.

## Clicks (fix first, as one "declick" pass)

- [x] **1. Parameter changes jump instead of gliding.**
  - *Fixed (2026-12-12):* track volume, pan and mute, the master level, delay and reverb mix,
    compressor makeup and the synth's cutoff glide over about 5 ms (`justice_dsp::smooth`),
    carried across program swaps. Tests: moving a fader and the master 40 dB mid-note adds no
    step larger than the music's own; the cutoff moves a quarter of the way in one block.
  - *Heard:* zipper noise or clicks when moving a fader, pan, the master level, or a synth
    or effect knob during playback. It will be worse once automation exists (M6).
  - *Why:* every edit sends the engine a new program, and its values (`track.gain`,
    `pan_left`/`pan_right`, `master_gain`, synth and effect settings) apply at once at the
    next block. Nothing in `justice-dsp` or `justice-engine` smooths a parameter.
  - *Fix:* a one-pole or linear ramp (about 5–20 ms) on gains, pan, master, filter cutoff and
    effect levels, kept across program swaps, as the delay time already does (`delay.rs`).

- [x] **2. Audio clips start and stop without fades.**
  - *Fixed (2026-12-12):* a clip that cuts into its file fades over 2 ms at that edge (a
    clip from the file's start keeps its attack); stopping, looping or jumping over a clip
    fades it out over 3 ms, and playback landing mid-clip fades it in. Test: start, stop and
    a short loop inside a loud tone add no step larger than the tone's own.
  - *Heard:* a click when a clip begins or ends mid-waveform, when playback stops over an
    audio clip, and when a loop jumps back.
  - *Why:* `audio_clips::render_add` plays the file sample-exactly between the clip's
    frames; fades default to 0 ms; stopping or looping ends the clip at once.
  - *Fix:* a short automatic fade (about 2–5 ms) at clip edges and on stop, loop wrap and
    seek, on top of the clip's own fades.

- [x] **3. A retriggered or stolen synth voice restarts from silence.**
  - *Fixed (2026-12-12):* a voice still sounding keeps its wave, its filter and its
    envelope's level; the new attack rises from there. Test: repeating a note and stealing the
    only voice at a peak of the wave step at most twice as far as the note itself (a restart
    from silence: ten times).
  - *Heard:* clicks on fast repeated notes, and when more notes play than the synth has
    voices.
  - *Why:* `synth.rs` `Voice::note_on` resets the oscillator, the filter state and the amp
    envelope of a voice that may still be sounding.
  - *Fix:* start the attack from the envelope's current level, keep the filter state, and
    fade out a stolen voice over a few milliseconds before reusing it.

- [x] **1b. The other knobs still jump.**
  - *Fixed (2026-12-19):* EQ band frequencies (on a log scale), gains and width, compressor
    threshold and ratio, delay feedback, reverb size and damping, and the synth's, Sampler's,
    piano's and drum pads' levels glide over about 5 ms like item 1. The EQ (now
    `justice_dsp::eq`) recomputes its filters every 16 frames while a setting moves. A drum
    hit starts at its pad's current level. The glide's landing threshold is now relative to
    the value, so large values (dB, log2 Hz) land instead of stopping 1e-4 short. Tests: an
    18 dB EQ boost under a tone, and a 40 dB threshold jump with instant attack, add no step
    larger than the signal's own.
  - EQ band gains and frequencies, compressor threshold and ratio, delay feedback, reverb
    size and damping, synth and instrument gain. Usually inaudible when turned by hand; it
    matters for automation (M6). Same fix as item 1.
  - *Now (2026-12-13):* automation moves these once per 64-frame block (1.3 ms), in steps.
    Volume and pan glide; a fast cutoff or EQ sweep may zipper until they are smoothed.

## Mix and master

- [x] **4. The master limiter is a soft clipper, on by default.**
  - *Fixed (2026-12-12):* `justice_dsp::limiter::Limiter`: 1.5 ms look-ahead, one gain for
    both channels, release from 40 ms (short bursts) to 500 ms (sustained limiting), and a
    true-peak ceiling of −1 dBTP from 4x oversampled detection. It is always in the path, so
    its 77-frame delay (at 48 kHz) never changes; exports trim it off. Tests: loud material
    stays under the ceiling between samples too (within 0.1 dB), a peak is met by a smooth
    dip, a steady tone gets a steady gain, switching it glides.
  - *Heard:* distortion on peaks once the mix goes above about −1 dBFS.
  - *Why:* `justice_dsp::limiter::SoftLimiter` bends each sample above 90% of the ceiling,
    per channel, with no gain reduction or look-ahead.
  - *Fix:* a look-ahead limiter with linked channels and program-dependent release (M6);
    oversampled true-peak detection for the ceiling.

- [x] **5. No plug-in latency compensation.**
  - *Fixed (2026-12-12):* latency is read from CLAP (latency extension), VST3
    (`getLatencySamples`) and VST2 (`initialDelay`), when a plug-in starts and on every tick;
    plug-ins that only know it once running get a block of silence before an export
    (`PluginHost::settle`). Every track is delayed to the slowest one, the metronome too; an
    export renders that much longer and trims it off the start. Tests: a plug-in that delays
    by 300 frames lines up exactly, live and exported; LSP's Limiter (5 ms look-ahead) on a
    track no longer moves it in an export.
  - *Heard:* a track with a plug-in that delays its output (linear-phase EQs, look-ahead
    limiters, several LSP plug-ins) plays late against the others: flamming, phasing on
    parallel material.
  - *Why:* the host does not read plug-in latency into the engine, and the engine does not
    delay the other tracks to match.
  - *Fix:* read latency from CLAP, VST3 and VST2; delay every other path to the longest
    one; update when a plug-in reports a change (M8).

## Instruments and input

- [x] **6. Pitched samples are interpolated linearly.**
  - *Fixed (2026-12-19):* the Sampler and drum pads read through `justice_dsp::interpolate`,
    a windowed-sinc reader (8 zero crossings each side, Kaiser window, one table) whose
    kernel widens with the pitch ratio up to 4×. Tests, linear vs now: a 5 kHz tone read
    1.37× faster leaves -35.5 dB vs -102.5 dB of spurious energy; 15 kHz read at 0.7×,
    -13.2 dB vs -91.5 dB of images; 15 kHz read 2× faster (past Nyquist) aliases at -3 dB vs
    -91.7 dB. Cost: 0.42% of a core per stereo voice at 1×, 0.73% at 2×, 1.36% at 4×
    (`interpolation_cost`, ignored test).
  - *Heard:* drum pads and the Sampler sound dull, or add aliasing, when played far from the
    sample's own pitch. Near the root note they are clean.
  - *Why:* `drums.rs` and `sampler.rs` read between frames with linear interpolation.
  - *Fix:* a short windowed-sinc or cubic (Hermite) interpolator, band-limited when pitching
    up.

- [x] **7. Live notes are timed to the audio buffer.**
  - *Fixed (2026-12-19):* live notes carry the time they arrived (`EngineHandle::note_on_at`).
    The audio thread places those that arrived since the last callback at the same distance
    into this one, one 64-frame block later (that block is never rendered yet), and splits
    the block there. Every note is late by the same buffer and block. A preallocated queue
    holds up to 128 waiting notes; a program swap plays the waiting ones at once. Test
    `live_notes_keep_their_timing_inside_a_buffer`, 256-frame buffers: 16 notes vary by 1
    frame (237 without the stamps).
  - *Heard:* notes from the computer keyboard or a MIDI keyboard start up to one buffer late
    (2.7 ms at 128 frames, 10.7 ms at 512), and the delay varies. Playback of written notes is
    sample-exact.
  - *Why:* live commands are applied when the audio callback starts, not at the time they
    arrived.
  - *Fix:* timestamp live events and place them at their frame inside the next buffer (a
    fixed latency of one buffer instead of a varying one); this matters for MIDI recording
    (M4/M5).

## Metering and export

- [x] **8. Meters show sample peaks only.**
  - *Fixed (2026-12-12):* the master strip shows short-term and integrated LUFS (BS.1770,
    gated), true peak and the limiter's gain reduction; integrated and peak start over with
    each playback. `justice render` prints both. Tests: EBU Tech 3341's 1 kHz tone reads
    within 0.1 LU, quiet and silent passages are gated out. RMS is measured but not shown.
  - *Missing:* RMS, loudness (LUFS) and true-peak readings; overs between samples, which
    appear after MP3 or AAC encoding, are not shown.
  - *Fix:* loudness and true-peak meters on the master (M6).

- [~] **9. Export is 24-bit WAV only, from the command line.**
  - *Fixed (2026-12-13):* the Export sheet (Ctrl+Shift+R) and `justice render --format` write
    WAV 24-bit, WAV 32-bit float, FLAC 24-bit (decodes to the WAV's samples exactly) and MP3
    320 kbit/s (through the system's `lame` or `ffmpeg`), song or loop, with stems.
  - *Missing:* 16-bit WAV with dither, and choosing the sample rate of the file.

## Robustness and resources

- [x] **10. Plug-ins run inside Justice's process.**
  - *Fixed (2026-12-12):* each plug-in runs in a `justice plugin-host` helper process, as
    planned below. Tests: a render through a helper equals one inside Justice sample for
    sample; a plug-in that aborts mid-render silences only its device. Measured: the 6-plug-in
    soak project costs 60% load against 50% inside Justice (power-saver, battery).
  - *Heard:* a plug-in that crashes takes Justice down with it (Vital's own UI thread did
    once, inside JUCE's X11 event handling). A plug-in that runs long no longer does: the audio
    thread drops to normal priority for a second instead (`rt_guard`), which costs a dropout.
  - *Seen:* Vital's VST2 (JUCE 6.0.5) crashed Justice twice on 2026-12-12, both times in its own
    message thread (`juce::WindowingHelpers::windowMessageReceive`, a use-after-free) while its
    editor was opening; Justice's threads were not calling into it.
  - *Fix:* run each plug-in in its own helper process (M8, moved up: next after this batch):
    - `justice-plugin-host`, one process per plug-in instance, loads it (CLAP, VST3 or VST2).
    - Audio and MIDI pass through a shared-memory ring per block; the audio thread only writes
      the inputs, wakes the helper and waits for the outputs with a deadline (no locks, no
      allocation). A helper late past the deadline costs that plug-in's block (silence), not
      a dropout for the whole mix.
    - Parameters, state save/restore, presets and the editor go over a message channel. The
      editor window stays an X11 window embedded by id, which works across processes.
    - A helper that dies is noticed within one block: its device goes silent, its card says
      "Crashed: click to reload", a notice names it, and reloading restores the state saved at
      the last change. Justice and the project stay open.
    - Cost: one process per plug-in and a context switch per block; measured before and after
      against the 24-track soak test, which must still run an hour without dropouts.

- [ ] **11. Long files are held whole in memory.**
  - *Limits:* a file is decoded fully, about 230 MB for 10 minutes of stereo at 48 kHz, and
    files are cut at 10 minutes (`MAX_SAMPLE_SECONDS`). Dropping a 4-minute song freezes the
    window for about 1 s while it decodes.
  - *Fix:* decode off the UI thread; stream long files from disk instead of holding them.
  - *Now (2026-12-19):* files dropped or double-clicked into the arrangement are decoded in
    the background (with a "Reading…" notice for big files), so the window no longer
    freezes. Streaming long files from disk, and the 10-minute cut, remain.

## Already sound

- Mixing is in 32-bit float throughout: nothing clips inside the engine, only at the
  output.
- Written notes are sample-accurate, and the output is identical at any buffer size (tested).
- Oscillators are band-limited (polyBLEP); the filter is a TPT state-variable filter, stable
  under fast changes.
- Effects flush denormals; pan is equal-power; export is 24-bit.
- Saturation runs at four times the rate (polyphase Kaiser half-band filters of 63 and 25
  taps) with antiderivative anti-aliasing: a C7 sine at full drive folds back below −100 dB
  (a plain tanh, about −17 dB), at about 1.5 % of a core per instance. Its loudness holds at
  any drive and input level (a fixed compensation, then a slow ~1 s gain match). It adds 37 frames of delay, matched on its dry signal.
- Files at another rate are resampled with a 32-tap windowed sinc (within −80 dB of ideal
  on a test tone, no aliasing when going down in rate).
- A one-hour playback of the 24-track demo had no dropouts.
- Live output is late by the limiter's look-ahead (1.6 ms) plus the slowest plug-in's
  latency; the playhead does not yet account for it.
- Known limit: an effect that waits behind a late plug-in (or a sidechained compressor
  whose sound waits for its source) starts its settings' 5 ms glide in the silence before
  its sound, so its first few milliseconds can differ from the same song without the
  plug-in. Later on they match to within 1e-5 (tested); changing it would change how
  existing songs render.
