# Glossary

**Arrangement** — The linear timeline where clips are placed over time. The place where a track is finished.

**Audio callback** — The function called by the audio driver to fill a buffer. It runs on a real-time thread with a hard deadline. Also called the audio thread or process callback.

**Block** — A fixed number of audio frames processed together. Justice uses a 64-frame internal block, independent of the device buffer size.

**Buffer size** — The number of frames requested by the audio device per callback. Larger buffers mean higher latency and more CPU headroom.

**Bus** — A track that receives audio from other tracks, used for grouping and shared processing.

**Clip** — A container of musical or audio content placed on a track. MIDI clips contain notes; audio clips reference a file.

**Clip launcher / session view** — A grid of clips organized by track and scene, used for jamming and live performance.

**DAW** — Digital Audio Workstation. Software for recording, editing, arranging and mixing audio and MIDI.

**dBFS** — Decibels relative to full scale. 0 dBFS is the digital maximum; values above it clip.

**Frame** — One sample for one channel. A stereo frame contains a left and a right sample. 48,000 frames per second at 48 kHz.

**Gain** — A multiplier applied to a signal, often expressed in dB.

**GPUI** — The GPU-accelerated Rust UI framework from Zed, used for Justice's interface.

**Latency** — The delay between an action (a key press, a note) and hearing the result. Dominated by buffer size and device/driver latency.

**Limiter** — A dynamics processor that prevents the signal from exceeding a ceiling.

**MIDI** — Musical Instrument Digital Interface. Note, controller and clock messages; not audio.

**MIDI Learn** — Assigning a hardware controller to a parameter by moving the control and selecting the target.

**Mixer** — The section that controls levels, pan, sends and effects for tracks and buses.

**PDC** — Plugin Delay Compensation. Aligning tracks that have different processing latencies so they stay in time.

**Piano roll** — A grid editor for MIDI notes, with pitch on the vertical axis and time on the horizontal axis.

**PPQ** — Pulses per quarter note. Justice uses 960 ticks per quarter note.

**Real-time safe** — Code that completes within a deadline without allocating, locking, performing I/O or waiting.

**Render / bounce** — Producing an audio file from the project, either offline (faster than real time) or in real time.

**Sample rate** — Frames per second, e.g. 44,100 or 48,000 Hz.

**Scene** — A row of clips in the clip launcher that can be launched together.

**Send** — A copy of a track's signal routed to a shared effect, typically reverb or delay.

**Snapshot** — An immutable copy of engine state or graph topology, prepared off the audio thread and swapped in at a block boundary.

**Take** — One recorded pass of an audio part. Multiple takes can be comped into a final performance.

**Tempo** — Speed in beats per minute (BPM).

**Tick** — A musical time unit. 960 ticks per quarter note in Justice.

**Track** — A lane in the arrangement containing clips, an instrument or audio input, and a channel strip.

**Transport** — Play, stop, record, loop and position controls.

**Voice** — One currently sounding note in a polyphonic instrument. A 16-voice synth can play 16 notes at once.

**Warp / time-stretch** — Changing the duration of audio without changing its pitch, or changing pitch without changing duration.

**Xrun** — An audio dropout caused by the callback missing its deadline or the buffer underrunning/overrunning.
