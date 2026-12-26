# Contributing

## Make or change a sound by ear

```bash
cargo run -p syzygy --example sound_lab
```

The sound lab is the instrument panel of the app, on its own. Every sound that comes
with the app is made in it. Pick a start under **New instrument**, or one that comes
with the app under **Open**, move the sliders, and **Listen**, or press **Play** to
hear it alone or in the starter groove. You can compare it with the sounds of the
kit. Then:

- **Save to the kit**, for an instrument of the kit, changes its sounds for every
  user, by writing them into `crates/document/assets/kit.json`. Patterns that use
  them sound different from then on, so say so in the release notes.
- **Save to the app**, for any other, makes it an instrument that every user has, by
  writing it into `crates/document/assets/instruments.json`. A sound there cannot play
  a WAV file. **Replace the saved one**, **Save as X 2** and **Remove from the app**
  work as they do in the app.
- **Copy code** gives you the chosen sound as Rust code, for a sound that is no
  instrument.

Start the app again to hear what you saved.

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

## Add a sound to an instrument of the kit

**Open** the instrument in the sound lab, choose the sound that comes nearest, **Add a
sound**, give it a name and **Save to the kit**. No code changes: the menu, playback,
export and saved files ask the kit what there is, and the tests check every sound in it.

**Do not reorder, rename or remove sounds.** A saved pattern refers to a sound by its
place in the list, so the lab saves only a list in which the sounds that were there
are where they were. The name of a sound is in no pattern. To give it another one,
change it in the file, and in `crates/document/src/storage.rs`, where a test lists the
released names. A sound that has not been released yet can be taken out of the file.

When the knobs are not enough, the kind of instrument lacks one, or a kind is missing.

## Add a kind of instrument

A kind is a set of knobs and what they do to the sound, such as `Drum`. Nearly
all of it is in one folder, `crates/audio/src/synth/design/`:

1. A new file with the struct, its knobs and how they make the sound. `bell.rs`
   is the shortest one to copy. The `knobs` list is the only place that says
   what a knob is called, what it does and how far it goes: the sliders and the
   saved files go by it.
2. In `design.rs`, a variant of `Design`, a blank design in `from_knobs` and an
   arm in each match. Add a fixed example for the knob tests.
3. The name of the struct in the `pub use` lines of `design.rs` and, one folder
   up, of `synth.rs`.

The names of kinds and knobs are in saved files, so they can never change after a
release. A new knob of an old kind must change nothing at its lowest, since that
is where it stands in older files and in `kit.json`. Add it to the test that lists the
released ones.

What a kind makes of its knobs is what the kit sounds like, and every instrument that
somebody made. A test in `design.rs` holds it to what it was. If you change it on
purpose, change the numbers there and say so in the release notes.

After a release, a new knob, kind or colour also needs a new file version, and so
does a new step unit or anything else new in a track, so that older releases say
that a file is from a later one instead of calling it broken. Let `version_for` in
`crates/document/src/storage.rs` choose a new version for the patterns that have it, and
for a knob, kind or colour raise `LIST_VERSION` in
`crates/document/src/instrument/shelf.rs` as well. Both must still read the older ones.

## List every choice

For an enum of unit variants, use `syzygy_engine::all_variants!` to build its
complete list. Rust checks that each variant appears once. You choose the order.
For example, `Instrument::ALL` sets the menu order and tells **Add track** which
unused instrument to try first.

Sample the list directly in property tests, as in `prop::sample::select(&CountIn::ALL)`.
Check any promised order independently. Keep deliberate subsets such as
`StepChoice::PRESETS` separate.

## Add an instrument to the kit

Make it in the sound lab and **Save to the app** if you can: it needs no code then. The
kit is only for an instrument that the code has to name, as the starter groove does.

There are three places in the code, one for each thing that has to be decided:

1. **What it is**, in `crates/engine/src/instrument.rs`: a variant of the enum, a
   place in `ALL` (and one more in its length), and a line in `facts` with its
   name, the id that saved files use, and its key in the General MIDI
   percussion map. The id can never change after a release.
2. **How it sounds**, in `crates/document/src/instrument/kit.rs`: a field of `Kit`
   named after the id, and what the compiler asks for then. The file needs it too: copy
   the sounds of another instrument in `crates/document/assets/kit.json` to its id, and
   make them its own in the sound lab. The first sound also starts a new
   instrument in both editors. Keep the preset settings in this file alone.
3. **Its colour**, in `shades` in `crates/document/src/colours.rs`: one for the
   dark theme and one for the light one, which the overview file has too. The tests
   say which colour it is too close to. Bright green is taken: it marks where tracks meet.

Then add it to the list of instruments under "Using it" in `README.md`.

Leave the list in `version_for` in `crates/document/src/storage.rs` as it is. It has what
Syzygy 0.5.5 and older know, so that a pattern with anything newer tells them so.
Later versions say by themselves which instrument or sound they do not know.

## Make a sound that is not an instrument

A click or a signal is made of a `Design` as well. Find it by ear in the sound lab, and
keep what **Copy code** gives as a `const` beside the code that plays it.
`design.sounds(sample_rate)` gives its samples. That takes some milliseconds and
allocates, so it is not for the audio thread. Nothing checks how such a sound turns
out: test it with `Flaw::of`, as the sounds of the kit are.

For another click of the metronome or length of the count-in, add a variant to
`ClickSound` or `CountIn` in `crates/audio/src/metronome.rs` and follow the compiler.
Choose its place in the menu in `ALL`. The settings file also needs a new version,
as [below](#add-a-setting).

## Add a setting

First decide whose it is. That is hard to change once it has been released:

| If you pass the pattern on to a friend, … | It belongs to | Where |
|---|---|---|
| they should hear or see it as you do | the track or the pattern | `TrackRow` or `Model` in `crates/document/src/model` |
| it is no business of theirs: it is how *you* practise | the app | `Settings` in `crates/document/src/settings.rs` |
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
  its own there. The compiler then asks for it in `crates/app/src/audio_link.rs`, which
  sends it, and in `crates/document/src/exports.rs`, which writes the WAV file.
- **MIDI and the overview**: they read the `Model` itself.

For the app, add the field to `Settings` and follow the compiler. It stops where the
file is written and where it is read. Again, two things are up to you:

- Raise `VERSION` in `settings.rs`, unless that was done since the last release. This
  goes for a new value of a setting too. The tests then want a file of the new version.
- Give a new field of the file a `#[serde(default)]`, since older files do not have it.
  The test of the older files fails without it.

The window draws the setting and changes `self.settings`. Nothing has to be told to
keep it. If the audio thread needs it, put it into `Wanted` in
`crates/app/src/audio_link.rs`, and the compiler asks for the rest.

## Before you commit

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
```

CI also holds production code at 100% line and function coverage. Sounds and
instruments added as above need no new tests for that. The README's
[Development](README.md#development) section has the rest.
