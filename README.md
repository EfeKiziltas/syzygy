# drumapp

A drum machine for practising polymetric and polyrhythmic patterns.

In a typical sequencer you place every stroke on one long timeline, so a
pattern where each limb cycles at a different length has to be written out
until the cycles meet again. Here each limb gets its own short cell that loops
independently, and the app works out the overlap.

- **Polymetry**: limbs share a pulse but loop cells of different lengths, for
  example 4 against 3 against 5.
- **Polyrhythm**: a limb can run at a ratio of the master tempo, for example
  5 strokes in the space of 4 beats, or at a free tempo of its own.
- **Free cells**: every step is an accent, a stroke, a ghost stroke or a rest,
  so `X.xx.` is a valid 5-step cell.

![The drumapp window while playing](crates/app/tests/snapshots/playing_ui.png)

Status: usable for practice. The built-in drum sounds are synthesised; you can
load your own WAV file for any track.

## Using it

```bash
cargo run --release
```

- **Play / Stop**: the button or the space bar.
- **Steps**: left click cycles rest, stroke, accent and ghost. Right click
  clears a step. You can also type a cell such as `X.xx.` (`X` accent, `x`
  stroke, `g` ghost, `.` rest).
- **Step duration**: pick a note value, or "Tuplet" for N strokes over M beats.
  Step squares are drawn as wide as they last, so tracks line up in time.
- **Sound**: every instrument has three built-in sounds, and "Load WAV…"
  uses a file of your own (up to 10 seconds).
- **Own tempo**: tick it to give a track its own BPM, so it drifts against
  the others. Changing the master tempo does not disturb it.
- **Volume and equalizer**: every track has a volume slider and, behind its
  "EQ" button, low, mid and high bands of ±12 dB. The master card has the same
  controls for the whole mix. Both are also applied to WAV export.
- **Realignment**: the top bar shows after how many beats every track is back
  at its first step together.
- **Open / Save as**: patterns are stored as readable JSON.
- **Export MIDI / WAV**: one realignment cycle, or 64 beats when the cycle is
  longer than 512 beats. MIDI has one track per limb on the General MIDI drum
  channel.

The window follows the system's light or dark theme.

## Architecture

A Cargo workspace of four crates. Dependencies point one way only.

| Crate | Path | Role |
|---|---|---|
| `drumapp` | `crates/app` | Desktop GUI |
| `drumapp-export` | `crates/export` | MIDI and WAV file contents |
| `drumapp-audio` | `crates/audio` | Real-time playback |
| `drumapp-engine` | `crates/engine` | Pattern logic, no audio and no UI |

Two rules shape the code:

- Musical time is exact (integers and fractions, never floats), so ratios
  cannot drift.
- The audio callback never allocates, locks or does I/O.

## Resource use

Measured on an Apple Silicon Mac with the release build and the default
four-track pattern:

| State | CPU | Memory footprint |
|---|---|---|
| Idle | 0.1% | 40–60 MB |
| Playing | 2–3.5% | 70–270 MB |

The ranges are what repeated runs of the same build gave; the memory while
playing is mostly graphics memory that macOS holds while frames are presented,
and it varies from run to run.

The window is only redrawn when something visible changes: while playing, at
the next moment a playhead square or the beat readout moves on. Rendering one
second of audio takes about 0.13 ms for 16 tracks, and about 2.2 ms when all
16 tracks also use their volume and equalizer.

### Latency

The app asks the audio device for a 256-frame buffer (5.3 ms at 48 kHz) and
falls back to the device's default if that is refused. The measured output
latency is shown in the top bar (7.6 ms on the built-in output of the test
machine), and the playhead is delayed by it so it matches what is heard.
Bluetooth output adds its own delay, typically 100 ms or more.

Two tests guard this: one fails if rendering a worst-case buffer takes more
than a quarter of its deadline, and a hardware test (not run in CI) fails if
the reported output latency exceeds 20 ms:

```bash
cargo test -p drumapp -- --ignored real_output
```

```bash
cargo bench --workspace
```

## Development

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Production code is held at 100% line and function coverage, checked in CI.
[COVERAGE.md](COVERAGE.md) has the command and the few files left out because
they need a real audio device, window or file dialog.

Nine tests are ignored by default because they need real hardware. One plays
through the audio output and eight render the screenshots in
`crates/app/tests/snapshots`:

```bash
cargo test -p drumapp -- --ignored
```

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.
