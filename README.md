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

![The drumapp window with four tracks](crates/app/tests/snapshots/default_ui.png)

Status: usable for practice. The drum sounds are synthesised placeholders.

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
- **Own tempo**: tick it to give a track its own BPM, so it drifts against
  the others.
- **Realignment**: the top bar shows after how many beats every track is back
  at its first step together.
- **Open / Save as**: patterns are stored as readable JSON.
- **Export MIDI / WAV**: one realignment cycle, or 64 beats when the cycle is
  longer than 512 beats. MIDI has one track per limb on the General MIDI drum
  channel.

Not built yet: sampled drum sounds and loading your own kit.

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

## Development

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Two tests are ignored by default because they need real hardware. One plays
through the audio output and one renders the screenshot above:

```bash
cargo test -p drumapp -- --ignored
```

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.
