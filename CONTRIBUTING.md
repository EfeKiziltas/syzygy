# Contributing

## Listen to a sound

```bash
cargo run -p syzygy-player --example audition -- cowbell
```

This plays every built-in sound of an instrument: ghost strokes, strokes,
accents, then a mix. Without a name it lists the instruments.

## Make an instrument by ear

```bash
cargo run -p syzygy --example sound_lab
```

The sound lab is the instrument panel of the app, on its own. Pick a start
under **New instrument**, or an instrument that comes with the app under
**Open**, move the sliders, and
**Listen**, or press **Play** to hear it alone or in the starter groove. You can
compare it with the sounds of the kit. Then:

- **Save to the app** makes it an instrument that every user has, by writing it
  into `crates/document/assets/instruments.json`. A sound there cannot play a WAV
  file. Start the app again to see it. **Replace the saved one**, **Save as X 2** and
  **Remove from the app** work as they do in the app.
- **Copy code** gives you the chosen sound as one more sound of a kit
  instrument, for the next section.

There are three kinds of instrument, each with its own knobs. They are in
`crates/audio/src/synth/design/`:

| Kind | For | Knobs |
|---|---|---|
| `Drum` | Kicks, snares, toms | pitch, length, pitch drop, overtones, click, snare wires, brightness, punch |
| `Bell` | Cowbells, ride bells | pitch, length, clank, overtones, stick, brightness |
| `Cymbal` | Rides, hi-hats, crashes | length, brightness, stick, ping, wash, ring |

All of them also have a `level`: how loud the sound is next to the rest of the kit.

Every user gets what is saved to the app, so it has to be good enough: heard next
to the kit, at once, and brighter the harder it is hit. The lab says what is wrong
when you save, and the tests check it again, for the kit too. The rules are in
`crates/audio/src/synth/flaw.rs`. Only your ears can tell whether it sounds good.

## Add a sound to an instrument

One file: the instrument's own in `crates/audio/src/synth/bank/`.

Add an entry **at the end** of `SOUNDS`. **Copy code** in the sound lab gives you one:

```rust
// A big, airy cymbal.
design(
    "Airy",
    Design::Cymbal(Cymbal {
        seconds: 3.0,
        brightness: 0.8,
        wash: 0.7,
        ..Cymbal::RIDE
    }),
),
```

If it is the first of its kind in the file, import what it uses:
`use super::design;` and `use crate::synth::{Cymbal, Design};`.

That is all: no other file changes. The menu, playback, export and saved files
ask the bank what there is, and the tests check every sound in it.

When the knobs are not enough, write the whole recipe. Copying the one that
comes closest is a good start:

```rust
// A dry jazz kick.
recipe(
    "Jazz",
    // What "Make my own…" starts from for this sound.
    Design::Drum(Drum { pitch_hz: 62.0, seconds: 0.33, ..Drum::KICK }),
    Recipe {
        seconds: 0.4,
        modes: &[mode(62.0, 1.0, 0.35), mode(99.0, 0.5, 0.2)],
        bursts: &[burst(0.2, (900.0, 3_000.0), 0.015, 1.0)],
        ..PLAIN
    },
),
```

`..PLAIN` fills in what you leave out. `bank.rs` explains each field; these
matter most:

| Field | What it does |
|---|---|
| `modes` | The tones, each with its frequency in Hz, its level and how long it rings |
| `bursts` | The noises: level, lowest and highest frequency, length, and how much more a hard hit makes |
| `shimmer` | The dense ringing of a cymbal |
| `edge_hz` | Lower is duller, and a ghost stroke is always duller than an accent |
| `level` | How loud it is next to the rest of the kit |

Ghost strokes, strokes and accents are all made from the same entry.

**Do not reorder or remove sounds.** A saved pattern refers to a sound by its
place in the list. Renaming one is safe, but a test in
`crates/document/src/storage.rs` lists the released names and has to follow.

## Add a kind of instrument

A kind is a set of knobs and what they do to the sound, such as `Drum`. Nearly
all of it is in one folder, `crates/audio/src/synth/design/`:

1. A new file with the struct, its knobs and how they make the sound. `bell.rs`
   is the shortest one to copy. The `knobs` list is the only place that says
   what a knob is called, what it does and how far it goes: the sliders and the
   saved files go by it.
2. In `design.rs`, a variant of `Design` and a line in `factory` and `factory_mut`,
   and in `start.rs` at least one `Start` that uses it.
3. The name of the struct in the `pub use` lines of `design.rs` and, one folder
   up, of `synth.rs`, so that the sounds of the kit can use it too.

The names of kinds and knobs are in saved files, so they can never change after a
release. A new knob of an old kind must change nothing at its lowest, since that
is where it stands in older files. Add it to the test that lists the released
ones.

After a release, a new knob, kind or colour also needs a new file version, and so
does a new step unit or anything else new in a track, so that older releases say
that a file is from a later one instead of calling it broken. Let `version_for` in
`crates/document/src/storage.rs` choose a new version for the patterns that have it, and
for a knob, kind or colour raise `LIST_VERSION` in
`crates/document/src/instrument/shelf.rs` as well. Both must still read the older ones.

## Add an instrument to the kit

Make it in the sound lab if you can: an instrument there can have several sounds
too, and it needs no code. The kit is for the two cases in which that is not enough:

- the code has to name the instrument, as the starter groove does, or
- the knobs cannot make its sound, so it needs a whole recipe.

There are three places in the code, one for each thing that has to be decided:

1. **What it is**, in `crates/engine/src/instrument.rs`: a variant of the enum, a
   place in `ALL` (and one more in its length), and a line in `facts` with its
   name, the id that saved files use, and its key in the General MIDI
   percussion map. The id can never change after a release.
2. **How it sounds**, in `crates/audio/src/synth/bank/`: a new file, named
   after the id, with its `SOUNDS`, one or more. Beside its recipe, each has the
   design that comes nearest, for those who pick **Make my own…** on it.
   `cowbell.rs` is a good one to copy, and `hi_hat.rs` for anything that shimmers.
   In `bank.rs` it needs a `mod` line and a line in `sounds`.
3. **Its colour**, in `shades` in `crates/document/src/colours.rs`: one for the
   dark theme and one for the light one, which the overview file has too. The tests
   say which colour it is too close to. Bright green is taken: it marks where tracks meet.

Then add it to the list of instruments under "Using it" in `README.md`.

The compiler points out what is missing in the code, with one exception: an
instrument that is not in `ALL` does not show up in the app.

Leave the list in `version_for` in `crates/document/src/storage.rs` as it is. It has what
Syzygy 0.5.5 and older know, so that a pattern with anything newer tells them so.
Later versions say by themselves which instrument or sound they do not know.

## Make a sound that is not an instrument

A click or a signal is made of a `Design` as well. Find it by ear in the sound lab,
take the `Design::…` out of what **Copy code** gives, which is an entry for the sound
bank, and keep it as a `const` beside the code that plays it.
`design.sounds(sample_rate)` gives its samples. That takes some milliseconds and
allocates, so it is not for the audio thread. Nothing checks how such a sound turns
out: test it with `Flaw::of`, as the sounds of the kit are.

## Add a setting

First decide whose it is. That is hard to change once it has been released:

| If you pass the pattern on to a friend, … | It belongs to | Where |
|---|---|---|
| they should hear or see it as you do | the track or the pattern | `TrackRow` or `Model` in `crates/document/src/model` |
| it is no business of theirs: it is how *you* practise | the app | a file of its own in the app's folder, next to `instruments.json` |
| there is nothing to pass on: it is how the window looks just now | the window | a field in `crates/app`, saved nowhere |

Undo, the "edited" mark and the recovery copy come by themselves with the first
kind, and must not know of the others.

For a track or a pattern, add the field and follow the compiler. It stops where the
setting is written to the file, where it is read, and at `version_for`. Two things
there are up to you, and older releases call the file broken if they are wrong:

- A pattern that uses the setting needs a version that no release knows yet: raise
  `FORMAT_VERSION` in `crates/document/src/storage.rs`, unless that was done since the
  last release. Every other pattern keeps the version it has now.
- Write the field only when it is used, as `muted` is.

The compiler does not say what else has to know of the setting:

- **Playback and WAV**, if it changes the sound: they are given a `Snapshot`, in
  `crates/document/src/arrangement.rs`. What takes a new arrangement goes into its
  `Tracks`, and nothing more is needed. What can change while it plays has a place of
  its own there, and is sent in `Sent::send` in `crates/app/src/audio_link.rs`.
- **MIDI and the overview**: they read the `Model` itself.

## Before you commit

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
```

CI also holds production code at 100% line and function coverage. Sounds and
instruments added as above need no new tests for that. The README's
[Development](README.md#development) section has the rest.
