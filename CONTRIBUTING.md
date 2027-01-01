# Contributing

## Make or change a sound by ear

```bash
cargo run --release -p syzygy --example sound_lab
```

Sound Lab uses the app's instrument editor. **New instrument** starts a copy
of a kit sound. Use **Add from kit…** to give your instrument more sounds.
**Open** edits a kit instrument, an instrument supplied with the app or a
draft from this session. Save any drafts you want before closing the lab.

Use **Listen** for one accent. Press **Play** with **Alone** for ghosts,
strokes and accents, or **In the groove** for the starter backing.
Switch between **This instrument** and a **Kit sound…**
to compare the same part with the same backing. The backing uses the starter
groove, leaving out parts that would double the instrument or need a third
hand. Try both stick and pedal sounds on the hi-hat.

- **Save Ride to the kit**, for example, writes the Ride sounds to
  `crates/document/assets/kit.json`. This changes how existing patterns
  sound for everyone who installs the next build. Mention it in release notes.
- **Save to the app** puts a made instrument in
  `crates/document/assets/instruments.json`. It cannot use personal WAV
  files. **Replace the saved one**, **Save as X 2** and **Remove from the app**
  work as they do in the app.
- **Copy code** puts the sound's design on the clipboard, for example to
  use for a metronome click.

While the lab checks and writes a file, you can still stop playback. If
another window has changed the same instrument, compare the two before
trying again. Rebuild the app to hear the changes there.

The three kinds of sound live in `crates/audio/src/synth/design/`.

| Kind | For | Knobs |
|---|---|---|
| `Drum` | Kicks, snares, toms | pitch, length, pitch drop, overtones, click, snare wires, brightness, punch |
| `Bell` | Cowbells, ride bells | pitch, length, clank, overtones, stick, brightness |
| `Cymbal` | Rides, hi-hats, crashes | length, brightness, stick, ping, wash, ring |

Each also has **Body** for resonance and **Level** for loudness in the kit.
Ghosts, strokes and accents each have their own tone. Where the strike has
a noise burst, each track cycles through three attacks at each strength.
Only the first 20 ms vary. They share the ringing tail. **Listen** uses the
first attack so you can compare small changes.

The lab and tests check the sounds at six sample rates from 44.1 to 192 kHz.
See `crates/audio/src/synth/flaw.rs` for the checks on attack, level and
brightness. Judge the sound by ear too. Listen to single hits and repeated
ones. A ride that sounds good once can whistle after several bars. Try
sixteenths at 140 BPM and eighths at 164 BPM in the app. Check that the
hi-hat pedal cuts an open stroke short in both playback and WAV.

## Add a sound to an instrument of the kit

**Open** the kit instrument and **Duplicate** the closest sound. Give the
copy a name and choose its technique. **Load knobs…** borrows another
sound's settings while preserving the technique and MIDI note. Adjust the
knobs and save. Sounds must have distinct designs and menu labels. A new
sound with an existing technique needs no new code.

**Append only.** A pattern stores a kit sound by position. The lab protects
existing names, positions and techniques. The tests in
`crates/document/src/instrument/kit.rs` check the slot order, technique and
note. The tests in `crates/document/src/storage.rs` also open older patterns,
including the former separate ride bell.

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

Choose the oldest file version that carries all the settings. In
`crates/document/src/storage.rs`, `version_for` uses pattern version 3 for
an explicit limb, a WAV over a non-first kit sound, or a made instrument
that needs the new format. The latter uses **Body**, a name that follows
the preset, a named technique or different MIDI notes across sounds.
`MadeInstrument::needs_new_format`
also selects version 2 of the instrument list. A kit preset alone saves
its index, even if its design uses **Body**.
Only independent copies with identical settings need pattern version 4.
They carry a local `instrument_copy` label so edits stay separate after
reopening. Tracks sharing one instrument keep the same label. The first
copy has no label, as in older files.

Pattern version 5 carries swing. The pattern and each track can have a
`swing` field. Omit it for a straight pattern or a track following the
pattern. Store an explicit straight track as `"straight"`, even if the
pattern is straight too. The other choices use `"eighth"` or `"sixteenth"`
with a percentage or an exact triplet, for example
`{"eighth":{"percent":60}}` or `{"sixteenth":"triplet"}`. Validate whole
percentages with `SwingAmount::new`. Straight patterns without overrides
still use the oldest version sufficient for the remaining settings.

For a new feel, [try the value first](TESTING.md#try-one-more-value).
Reuse an existing percentage when it is exact. For a new exact proportion,
extend [`ExactRatio`](crates/engine/src/swing.rs) and its `ALL` list.
Follow the compiler through timing, [labels](crates/app/src/ui/swing.rs),
[storage](crates/document/src/storage.rs) and the [player](crates/player/src/player.rs).
Check the reverse conversions too. A new byte can still decode as straight.
Test both subdivisions, pattern and track overrides, and file version selection.
Keep existing encodings readable. Require a newer file version only for
patterns that use the new ratio, including a single track override.
Try declaring such a file as version 5. The reader must refuse it. Check
that correctly versioned patterns reopen through sessions and recovery.

Apply `StepDuration::swung` before converting the track to master beats.
Use `time_of` and `duration_at` for actual positions and widths. The nominal
`beats` is for the editing grid. The cycle includes the swing phase as
well as the cell. Use `Track::indexed_strokes` when filtering out rests but
keeping each hit's place in the cycle. For display, `StepDuration::position_at`
gives the absolute step and next boundary in beats.

The sequencer keeps the clocks from before a batch of edits, keyed by
track ID for at most `MAX_TRACKS` tracks. Removing and restoring a track
in that batch preserves the offbeat it still owes. A nonempty render or
a restart ends the batch. A separate question is which clock a listener
hears while those frames travel to the speakers.

For each track and the master, the sequencer remembers the current clock
and 32 earlier transitions in a fixed ring. Each entry starts on a frame
and gives the exact beat, tempo and grid, plus the track’s phase and
cell length or the count-in length and bar.
Play sets the count length. A new bar takes effect on the next click.
Only a change of rate, phase, grid, cell length or count that reaches a
sample uses space. Moving a row keeps its ring. Neither the pre-edit
snapshot nor hi-hat lookahead copies that ring. The count and groove share one frame
counter. Play starts a new run, as does playback on a replacement device.

At 48 kHz with 256-frame buffers, 100 ms of output delay can span 19
buffer changes. With more than 32 transitions in flight, the display
extends the oldest retained clock backwards to the requested frame,
clamping at the start of that clock's count or pattern. It recovers as
soon as that frame enters the retained range. Playback and WAV timing
are unaffected.

Read the clocks, grids and output delay together with `Player::playback`.
The sequencer has already applied the delay, including any tempo changes.
When several steps share one sample, the playhead shows the last of
them. The first step at or beyond the next half-frame belongs to a later
sample, even when the buffer starts on the downbeat after a count.
`Player::position_beats` and `Player::track_position_beats` still follow the
renderer. Match each row by track ID. While the callback is publishing,
the window uses the last complete reading and tries again on the next
frame when `Playback::cached` is set. `Playback::grid_change` gives the
earliest pending change of rate, phase, grid, cell length or count.
Allow a buffer for the next reading. The arrangement, tempo and metronome
can reach a full queue separately. Recheck the clocks as each change
is accepted. A forced resend keeps the device’s last accepted rate.

Wrap the playhead at the published `TrackPosition::cell_len`. The row
can already have more or fewer squares. The overview checks the audible
grid, length, rate and phase against the score it has laid out, even
when a control higher in the window has already changed the model.

Use `Playback::count_bar` for the click reaching the listener. For each
matched track, `TrackPosition::shifted` says whether it has moved away
from its phase for a fresh Play. `Track::in_phase_on` compares the exact
local beat with the beat a fresh start would reach at the current rates.
A whole number of cell and swing cycles makes no difference. Use the
local grid in effect at that frame, including a swing change within a
buffer. A length edit can change the answer even at a steady tempo.
While either clock predates its retained history, no shift can be
confirmed. The next reading within both rings restores the comparison.

When a release adds a new kind, knob, colour or track setting, check
`FORMAT_VERSION` there and `LIST_VERSION` in
`crates/document/src/instrument/shelf.rs` for anything saved on the list.
Raise each affected version once per release. Test reading the older files
and refusing a newer version without overwriting it.

## Playback snapshots

Construct a [`Snapshot`](crates/document/src/arrangement.rs) with `Snapshot::of`.
It keeps track IDs, local tempos, voices and mixer strips in the same row
order. Use `Snapshot::playback()` to borrow them together. WAV preparation
also needs the separate mute and solo decisions. A track with zero gain
can still be unmuted.

For redraw, `Layout::changes_clocks` checks IDs in order first. Once they
match, comparing tempo slices is enough for the tempo part of that check.
For alignment, a move alone need not change a track's clock. Keep matching
by ID in `Layout::changes_track_tempo`. Move two rows at the same tempo,
then repeat with only one row at its own, different tempo. Neither move
should count as a tempo change. Also edit the tempo without moving a row.

## List every choice

For an enum of unit variants, use `syzygy_engine::all_variants!` to build its
complete list. Rust checks that each variant appears once. You choose the order.
For example, `Instrument::ALL` sets the menu order and tells **Add track** which
unused instrument to try first.

Sample the list directly in property tests, as in `prop::sample::select(&CountIn::ALL)`.
Check any promised order independently. Keep deliberate subsets such as
`StepChoice::PRESETS` separate.

## Add an instrument to the kit

Prefer **Save to the app** for an instrument that needs no new playing
technique. Use a kit instrument when the code needs to name it, for example
in the starter groove.

1. For a new instrument add its variant, `ALL` entry, name, permanent file
   ID and default stroke in `crates/engine/src/instrument.rs`.
2. For a new way to play it, add an `Articulation` and its `ALL` entry in
   `crates/engine/src/articulation.rs`. Its `info` gives the instrument,
   permanent ID, label, usual limb, General MIDI note and any hi-hat closure.
   Check `area` if a single-area instrument gains a second one. Two strokes
   can share a MIDI note. Use the technique to identify them.
3. For a new instrument add a field to `KitFile` in
   `crates/document/src/instrument/kit.rs` and follow the compiler. Put its
   sounds in `crates/document/assets/kit.json` under the instrument ID. Keep
   presets in this file alone. Playback and both editors use the same
   `Kit`. The first sound is the default. `Kit::preset` finds the first
   sound for a particular technique.
4. Give a new instrument a colour for each theme in `shades` in
   `crates/document/src/colours.rs`. The overview file uses them too.
   The tests tell you which colours are too close. Bright green marks
   where tracks meet.

Update the instrument list in `README.md`. Leave the original instruments
and sounds in `version_for` alone. They describe what versions up to 0.5.5
could open. Later readers can report an unknown instrument or sound.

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

- For **playback and WAV**, put changes that require a new arrangement in
  `Tracks` and check `Tracks::same_playback`. Give independently adjustable
  settings their own field in the [snapshot](#playback-snapshots).
  When adding a field to the borrowed `Playback` view, follow the compiler
  through `crates/app/src/audio_link.rs` and `crates/document/src/exports.rs`.
  Check which changes rebuild the arrangement and which reuse it.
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
