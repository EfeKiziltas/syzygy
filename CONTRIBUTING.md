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

The app and Sound Lab share [sound preparation](crates/app/src/preparation.rs).
Each window owns its sound library and runs at most one batch of missing
designs at a time. The worker gets only designs and a sample rate. When it
finishes, the window checks the current selection and assembles the latest
mix. Keep file checks, playback commands and notices out of the worker.

- **Save Ride to the kit**, for example, writes the Ride sounds to
  `crates/document/assets/kit.json`. This changes how existing patterns
  sound for everyone who installs the next build. Mention it in release notes.
- **Save to the app** puts a made instrument in
  `crates/document/assets/instruments.json`. It cannot use personal WAV
  files. **Replace the saved one**, **Save as X 2** and **Remove from the app**
  work as they do in the app.
- **Copy code** puts the sound's design on the clipboard, for example to
  use for a metronome click.

Use one version of Sound Lab at a time to edit the same kit or instrument
list. Different versions can use different locks and overwrite each other’s
changes. While the lab checks and writes a file, you can still stop playback.
If another window has changed the same instrument, compare the two before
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
note. The [pattern tests](crates/document/src/storage.rs) verify that
the file ID `ride_bell` selects the corresponding Ride sound.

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

Keep published kind and knob names stable. They are file keys. A missing
knob takes its minimum value, so that value must leave the sound unchanged
in saved instruments and `kit.json`. Add the knob to the test of published
keys. Changes to synthesis affect both the kit and user instruments. For
an intentional change, update the reference values in `design.rs` and
describe the audible difference in the release notes.

### Add a knob to an existing kind

Follow **Body** in [`SoundDto::of` and `MadeInstrument::needs_new_format`](crates/document/src/instrument/file.rs).
Omit the new key at its minimum. A reader that does not know the key
rejects it even at that value. Above the minimum, write the key and
[require a format that supports it](#choose-a-file-format).

Test both values in a pattern and an [instrument list](crates/document/src/instrument/shelf.rs).
Check the key and version in the JSON before reopening. Keep files that
use only existing settings at their current versions. Raising `LIST_VERSION`
alone upgrades every list that uses the extended format.

## Choose a file format

[`version_for`](crates/document/src/storage.rs) writes the lowest pattern
version that preserves every setting. Use the highest requirement present
in the pattern.

| Minimum version | When it applies |
|---|---|
| 1 | The instruments, sounds, steps and strokes in `version_for`'s fixed base set. |
| 2 | Instruments or sound slots outside that set, including user instruments. |
| 3 | An explicit limb, a WAV over a non-first kit sound or a user instrument that needs the extended format. |
| 4 | Independent copies of a user instrument whose saved settings match. |
| 5 | Pattern swing or any track swing override, including an explicit straight track. |

- [`MadeInstrument::needs_new_format`](crates/document/src/instrument/file.rs)
  checks **Body**, a name that follows the preset, a named technique and
  different MIDI notes across sounds. Any of these also requires version 2
  of the instrument list. A kit preset saves its index even when it uses **Body**.
- `instrument_copy` is local to the pattern. Shared tracks need the same
  label. The first copy has no label. Reopen and edit a copy to test independence.
- Omit `swing` on a straight pattern and on tracks following the pattern.
  Write `"straight"` for a track fixed to straight, even when the pattern
  is straight. Examples for the two subdivisions are
  `{"eighth":{"percent":60}}` and `{"sixteenth":"triplet"}`.
  Validate whole percentages with `SwingAmount::new`.

When adding a kind, knob, colour or track setting, check `FORMAT_VERSION`
and, for saved instruments, [`LIST_VERSION`](crates/document/src/instrument/shelf.rs).
Raise each affected version once per release. Test reading existing files
and refusing a newer version without overwriting it.

## Add a swing choice

[Try the value in a copy](TESTING.md#try-one-more-value). Reuse a percentage
if it represents the feel exactly. For a new exact proportion, extend
[`ExactRatio`](crates/engine/src/swing.rs) and its `ALL` list.

1. Follow compiler errors through timing, [labels](crates/app/src/ui/swing.rs),
   [storage](crates/document/src/storage.rs) and the [player](crates/player/src/player.rs).
   Check each decoder independently. An unknown byte can decode as straight.
2. Test both subdivisions at pattern and track level. Preserve existing
   encodings. Require the new file version only when the ratio is used,
   including a single track override.
3. Declare the new ratio in a version 5 file and check that the reader
   refuses it. Reopen correctly versioned files through sessions and recovery.

## Timing and the playhead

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

## Playback snapshots

Use [`Snapshot::of`](crates/document/src/arrangement.rs) to collect track IDs,
local tempos, voices and mixer strips in row order. Borrow them together
with `Snapshot::playback()`. WAV preparation also needs the mute and solo
decisions. A track with zero gain can still be unmuted.

| Decision | Compare | Check |
|---|---|---|
| Redraw | `Layout::changes_clocks` compares IDs in order. With matching order it can compare tempo slices directly. | Swap two equal-tempo rows. Redraw must notice. |
| Alignment | `Layout::changes_track_tempo` matches tempos by ID. | Repeat the swap with one independent tempo. Neither move changes a track's tempo. Edit the tempo in place and expect a change. |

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

Update the instrument list in `README.md`. Keep the base set in
`version_for` fixed. A file that understates its [required version](#choose-a-file-format)
can be mistaken for a broken file, putting recovery copies at risk.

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

Choose the owner by asking what should travel with the pattern.

| Scope | Owner | Persistence |
|---|---|---|
| What another drummer should hear or see | `TrackRow` or `Model` | Pattern, Undo, edited flag and recovery |
| How the user practises | `Settings` | App settings only |
| Temporary window state | A field in `crates/app` | None |

### Pattern and track settings

Follow the compiler through reading, writing and [file version selection](#choose-a-file-format).
Write the field only when used, as for `muted`. Raise the required version
only for patterns that use it. Check the consumers the compiler can miss.

- **Playback and WAV** use [snapshots](#playback-snapshots). Put changes
  that require a new arrangement in `Tracks` and check `Tracks::same_playback`.
  Give independently adjustable settings their own snapshot field. Follow
  changes to the borrowed `Playback` view through `crates/app/src/audio_link.rs`
  and `crates/document/src/exports.rs`. Check which edits rebuild or reuse the arrangement.
- **MIDI and the overview** read `Model` directly.

### App settings

Add the field to [`Settings`](crates/document/src/settings.rs) and update
both reader and writer. Raise `VERSION` once per release, including when
adding a possible value. Give new fields `#[serde(default)]`. Test a file
without the field and one at the new version.

The window edits `self.settings`. Persistence follows automatically. If
audio needs the setting, add it to `Wanted` in `crates/app/src/audio_link.rs`
and follow the compiler.

## Before you commit

Run the [required checks](CLAUDE.md#done-means), including the
[coverage gate](COVERAGE.md#command). See [Development](README.md#development)
for the tests that need a display or audio output.
