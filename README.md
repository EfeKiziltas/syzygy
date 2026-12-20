# drumapp

A drum machine for practising polymetric and polyrhythmic patterns.

In a typical sequencer you place every stroke on one long timeline, so a
pattern where each limb cycles at a different length has to be written out
until the cycles meet again. Here each limb gets its own short cell that loops
independently, and the app works out the overlap.

- **Polymetry**: limbs share a pulse but loop cells of different lengths, for
  example 4 against 3 against 5.
- **Polyrhythm**: a limb can run at a ratio of the master tempo, for example
  5 strokes in the space of 4 beats.
- **Free cells**: every step is an accent, a stroke, a ghost stroke or a rest,
  so `X.xx.` is a valid 5-step cell.

Status: early development. Nothing is playable yet.

## Architecture

A Cargo workspace of three crates. Dependencies point one way only.

| Crate | Path | Role |
|---|---|---|
| `drumapp` | `crates/app` | Desktop GUI |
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
cargo run
```

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.
