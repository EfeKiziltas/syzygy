<p align="center">
  <img src="assets/logo.svg" alt="Syzygy logo: three orbits with three, four and five dots, aligned at the top" width="160">
</p>

# Syzygy

A drum machine for practising polymetric and polyrhythmic patterns. A syzygy
is the alignment of celestial bodies. Syzygy works out when all the tracks
line up again.

Write a short repeating cell for each part. For example, put the ride on
a seven-step loop and the kick on three. You can practise the overlap
without writing out all 21 steps. Use as many tracks as the parts need,
even if one hand moves between them.

- **Polymetry** lets tracks share a pulse and loop at different lengths.
- **Polyrhythm** lets a track play, for example, five steps in the space of
  four beats. A track can also have a free tempo of its own.
- **Free cells** can mix accents, strokes, ghosts and rests in any order.
  Try `X.xx.` for a five-step cell.

![The Syzygy window while playing: four tracks with cells of different lengths, and below them the overview of the whole cycle](crates/app/tests/snapshots/readme_ui.png)

Status: usable for practice. The built-in drum sounds are synthesised; you can
load your own WAV file for any track.

## Getting the app

macOS is the supported platform. On Linux the code is built and its tests run
in CI, but the app itself is not tried there. Windows is untested.
There are two ways to get Syzygy: download it ready made, or build it yourself.

### Option 1: download the app (no building)

1. Open <https://github.com/EfeKiziltas/syzygy/releases/latest> in your browser.
2. Under "Assets", download `Syzygy-…-macos-universal.zip`. It works on both
   Apple silicon and Intel Macs.
3. Double-click the zip in your Downloads folder to unzip it. You get
   `Syzygy.app`.
4. Drag `Syzygy.app` into your Applications folder.
5. Open it by double-clicking. **The first launch is blocked.** The app is not
   signed with a paid Apple developer certificate, so macOS shows a message
   that it cannot check the app for malicious software. This is expected, and
   you only do the following once:
   1. Close the message (click "Done").
   2. Open System Settings, then Privacy & Security, and scroll down to the
      Security section. It says "Syzygy was blocked".
   3. Click "Open Anyway", confirm with your password or Touch ID, and click
      "Open" in the next dialog.

If you prefer the terminal, this one command removes the block (it takes a
second):

```bash
xattr -dr com.apple.quarantine /Applications/Syzygy.app
```

### Option 2: build it yourself

You need about 15 minutes and roughly 3 GB of free disk space, most of it for
Apple's tools and Rust. Every command below is typed into the Terminal and
confirmed with Return.

1. **Open Terminal.** Press Command and Space, type `Terminal`, press Return.
   A window with a text prompt opens.

2. **Install Apple's command line tools.** They contain the compiler and linker
   that Rust needs. A dialog appears; click "Install" and wait, this takes
   several minutes. If they are already installed it tells you so.

   ```bash
   xcode-select --install
   ```

3. **Install Rust.** This is the official installer from <https://rustup.rs>.
   When it asks, press Return to accept the default installation (about a
   minute). Afterwards close the Terminal window and open a new one, so the
   new tools are found.

   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

4. **Get the code.** Either use git, which downloads the project into a new
   folder called `syzygy`:

   ```bash
   git clone https://github.com/EfeKiziltas/syzygy.git
   ```

   Then go into that folder:

   ```bash
   cd syzygy
   ```

   Or, without git: on the project page click the green "Code" button, then
   "Download ZIP", unzip it, and in Terminal type `cd ` (with a space) and drag
   the unzipped folder onto the window, then press Return.

5. **Build and start the app.** The first build downloads and compiles
   everything and takes a few minutes. Later starts are instant.

   ```bash
   cargo run --release
   ```

6. **Optional: make a double-clickable app.** This creates `Syzygy.app` in
   `target/release/bundle`, which you can drag into Applications. It takes a
   second once step 5 has finished.

   ```bash
   ./scripts/bundle-macos.sh
   ```

### Troubleshooting

- `cargo: command not found`: open a new Terminal window, or run
  `source "$HOME/.cargo/env"` in the current one.
- No sound: check the output device in macOS System Settings, Sound. The app
  shows a red notice when it has no audio device.
- Sound is delayed on Bluetooth headphones: that delay comes from the
  Bluetooth connection itself. Use wired headphones or the built-in speakers.
- The build fails with linker errors: the command line tools step (step 2) was
  skipped or did not finish. Run it again.

## Using it

The window opens at 1000 × 736 points when space allows. All four starter
tracks and **Add track** fit at that size while the metronome is off. On smaller
screens, scroll down to reach the lower tracks and the overview.

- **Play / Stop**: the button or the space bar. While you type in a text field,
  or the keyboard is on a control that you went to with Tab, the space bar belongs
  to that; Escape takes the keyboard off it.
- **Swing** sits beside BPM. Choose **1/8 swing** to delay the second eighth
  of each beat. On a sixteenth grid this stretches the first two steps equally
  and shortens the last two. Choose **1/16 swing** to delay the second step of
  each pair of sixteenths. Eighths then stay even. Quarters, triplets, other
  tuplets and the metronome always stay even.
  - **Straight (50%)** gives both notes equal time. The default swing is 60%.
    Drag or type 51 to 75 for the share of the pair taken by the first note.
    For a 3:1 feel, set 75%. For an exact 2:1 feel, choose **1/8 shuffle**
    or **1/16 shuffle**. Play `Xx` on an eighth-note grid and switch from
    Straight to 1/8 shuffle to hear the first and third parts of a triplet.
    At 67% the second stroke falls a little later.
  - Tracks start on **Follow pattern**. To keep the kick even, choose
    **Straight (50%)** on its own Swing menu. Give the ride its own amount
    in the same way. Choose **Follow pattern** to link it again.
    **Straight on this grid** means the track keeps your choice but plays
    evenly. Switch to a compatible grid to hear the swing again.
  - Each track uses its own beat. A swing edit starts on the next beat
    after the audio thread receives it. A full queue can delay the change.
    Changing the note length replaces the grid and its timing immediately.
  - Rests count and the pair continues across the end of the cell. With
    1/16 swing, a three-step kick repeats its complete timing after six
    steps. Saving, Undo, MIDI and WAV all keep the feel.
  - To share with someone whose app reads up to [pattern format 4](CONTRIBUTING.md#choose-a-file-format),
    choose **Straight (50%)** for the pattern and **Follow pattern** for
    every track. Use **Save as** to save the straight copy under a new
    name and keep the original groove.
- **Metronome and count-in**: tick "Metronome" in the top bar to set a
  count-in, a click while playing, or both. Hover over the switch for a reminder.
  The click marks each quarter note. The switch starts off. Tick it to see
  these settings below it.
  - **Sound**: Click, Wood block or Beep. While stopped, you hear the one you pick.
  - The slider is how loud it clicks. The master volume and equalizer act on it too.
  - **Beats in a bar**, from 1 to 16. The first beat of a bar clicks higher, and
    the top bar counts in such bars when it says where the tracks realign.
  - **Count-in**: how much it counts before the tracks start when you press Play:
    1 bar, 2 bars, or Off. The top bar shows the beat. With two bars you see
    “Count-in 3” in the first bar and “Last bar · 3” in the second. A one-bar
    count starts at “Last bar · 1”. Stop ends the count, and unticking the metronome starts the tracks at once. Another
    length counts from the next Play on. Changing **Beats in a bar** during
    a count changes the numbering from the next click you hear.
  - **Click while playing**: untick it to hear only the count-in, and then the tracks
    by themselves. Without a count-in it always clicks. This changes from the next
    beat on, also in the middle of a groove.

  If you tick "Metronome" while the tracks play, it does not count in. It follows the
  tempo in the top bar, not a track's own tempo. The metronome is how you practise
  and not part of a pattern: no file you save or export has it, Undo leaves it
  alone, and it is as you left it at the next launch. On macOS that is kept in
  `~/Library/Application Support/Syzygy/settings.json`. A file there that cannot be
  read is left alone, and nothing new is kept until you move it aside and start Syzygy
  again; a notice says so.
- **Menu bar** (macOS): File has Open (⌘O), Save (⌘S), Save As (⇧⌘S),
  Export MIDI (⌘E), Export WAV (⇧⌘E), Export Overview and Quit (⌘Q); Edit has
  Undo (⌘Z), Redo (⇧⌘Z) and New Instrument, with its list of what to start
  from; Playback has Play / Stop; Window
  and Help are the usual ones, and Help links to the project page. The buttons under the transport do the same. While the
  app asks about unsaved changes or offers to restore a pattern, only Quit and
  the project page link work.
- **Undo and redo**: the Undo and Redo buttons, the Edit menu and ⌘Z / ⇧⌘Z
  step through the last 100 changes to the pattern: steps, sounds, limbs,
  volumes, EQ, tempos, mute and solo, and adding or removing tracks. A drag
  or a stretch of typing counts as one change. Playback keeps going. Opening
  a file starts a new history; saving does not. While you type in a text
  field, Undo and Redo apply to that text first.
- **Mute and solo**: hover over **M** (mute) or **S** (solo) on any track
  for a reminder. A muted track is silent, even if soloed. While any track
  is soloed, only the soloed tracks are heard. Volume and equalizer are
  not changed. The pattern saves both switches. Each defaults to off when
  missing. WAV export applies them and MIDI export leaves out silent
  tracks. A silent track starts no sounds at all, so it never takes a voice
  from one that is still ringing.
- **Track order**: drag a track by the handle at its left to move it up or
  down; a line shows where it will land, the list scrolls when the pointer
  nears its edge, and Escape cancels. With the handle
  focused, the up and down arrow keys move the track one place. The handle
  keeps the keyboard so the keys can be pressed again; Escape gives it back,
  and the space bar then plays and stops as usual. The overview,
  the saved pattern and the exports follow the new order. Every track keeps
  its place in time while playing, so what is heard does not change; only
  when all 64 voices are ringing can the order decide which one is cut off.
- **Steps**: left click cycles rest, stroke, accent and ghost. Right click
  clears a step. You can also type a cell such as `X.xx.` (`X` accent, `x`
  stroke, `g` ghost, `.` rest). Hover over the notation field to see the key.
  If you type an unknown symbol, the error lists the symbols you can use.
- **Step duration**: pick a note value, or "Tuplet" for N steps over M beats.
  Hover over either number for help. They set the spacing between steps.
  The − and + buttons set the length shown as "Repeats after 4 steps".
  For example, with 5 steps over 4 beats, a four-step pattern repeats after
  3⅕ beats. Rests count as steps.
  The editing grid uses the written note length. The playhead follows the
  swing and repeat you hear. If you remove the step that is still
  sounding, the highlight returns at the next visible step.
  At extreme tempo ratios the grid limits
  the width for readability, so the squares may no longer line up across
  tracks. Playback timing stays exact. On narrow steps a mark above shows
  the playhead and a mark below shows keyboard focus.
- **Instruments** include kick, snare, hi-hat, ride, cowbell, tom and any
  that you make yourself. The menu beside the instrument picks a stroke
  and its sound. Try **Ride** on two tracks, with **Bow · Dark** on one and
  **Bell · Ping** on the other. While stopped you hear a change once.
- **Hands and feet** are set beside the sound. **Either hand** uses a free
  hand at each stroke. You can play the ride with your right hand and a
  stick hi-hat with your left. Choose a particular hand to practise a set
  sticking. The kick starts on the right foot (RF), the hi-hat pedal on the
  left (LF). You can swap feet. Switching between a stick sound and a pedal
  sound resets an incompatible choice. Assignments affect the overview
  only, so you can still play, save and export any pattern.
- **Hi-hat** tracks share one pair of cymbals. Strike the bow, edge or bell
  closed, half-open or open. For a foot stroke, choose **Pedal · Chick** or
  **Foot splash**. Closing the hats cuts the wash short. If two openings
  coincide, you hear the tighter one. Try changing the starter's chick to
  **Bow · Open**. Nine places in the cycle now ask for three hands. Undo
  returns the part to the left foot without changing its rhythm.
- **Making an instrument** starts with a sound. Choose **New instrument**
  beside **Add track**, then an instrument and a sound. The new track opens
  its editor. To start with the sound already on a track, choose **Make my
  own…** in its instrument menu, or **Make a copy of…** for one somebody
  made. **Edit instrument** opens and closes the panel.
  - Give it a name and a colour. You hear a change when you let go of a
    slider or a moment after the last key press. **Body** brings out the
    resonance of the head or metal. **Listen** plays the sound unless its
    track is muted or another track plays solo.
  - Syzygy builds new drum sounds in the background. You can keep editing
    and playing with the current sound while the next one is being made.
    Opening a different pattern fades out the old groove. **Play** and
    **Listen** wait for the latest sound. **Stop** cancels a pending start.
    Loading a WAV file can still briefly pause the window.
  - **Add from kit…** adds another stroke or sound. **Duplicate** gives you
    a copy to experiment with. Choose which sound each track plays. Edits
    to a sound reach every track using it, and Undo takes them back.
    **Remove this sound** takes one away. You can keep 1 to 16 sounds.
  - **Load preset…** replaces the selected sound's knobs, playing technique
    and MIDI note. A preset name follows the new sound until you give it
    a name of your own. **Played as** tells Syzygy which limbs can play a
    stroke and whether it closes the hi-hat. Choosing a different technique
    sets its standard MIDI note and leaves the knobs alone. **Other** keeps
    the note and lets you assign any hand or foot.
  - **MIDI export note** chooses what other programs play for that sound.
    Changing the note leaves the sound you hear here alone.
  - A pattern stores the instrument, including its sounds. If you use WAV
    files, send those along with the pattern. Use this version or later to
    open patterns with the new sounds, techniques or limb choices.
  - Choose an instrument under **In this pattern** to share edits with the
    tracks already using it. Separate copies stay separate after reopening,
    even when every setting matches. If names match, use the track numbers
    and colours in the menu to tell them apart.
  - **Save to my instruments** lets you use it in other patterns. Changing
    or removing it there leaves existing patterns alone. If a different one
    has the same name, choose **Replace the saved one** or save under a new
    name. On macOS the list is
    `~/Library/Application Support/Syzygy/instruments.json`. Use one
    version of Syzygy at a time when editing the same instrument list.
- **Sound** is modelled on an acoustic kit. A harder hit is brighter as
  well as louder. Repeated hits on a track vary a little at the start.
  **Load WAV…** uses your own file (up to 10 seconds, uncompressed, with
  8, 16, 24 or 32 bits). Hit strength then changes volume alone. On a kit
  track the file takes the place of the chosen sound on that track. It
  keeps the playing technique and note. On an instrument you made it adds
  a sound named after the file. **Use the knobs instead** takes the file
  off that sound again.
  A file that could not be loaded
  is not read again until it changes on disk or you pick it again. Pressing Play
  looks for it again too, so a file you put back is heard without picking it.
  A file that was loaded stays in memory. Opening a pattern and exporting a
  WAV file check whether it changed on disk since, and read a changed one
  again, for playback too. A file that was loaded within three seconds of
  being written is read again at that check in any case, since a second
  writing that soon can look the same from outside. If it is the same,
  playback is left alone, so a sound that is ringing rings on. The same
  check lets playback try a file again that could not be loaded before.
- **Own tempo**: tick it to give a track its own BPM, so it drifts against
  the others. Changing the master tempo does not disturb it. If a tempo
  change moves a track out of line, the top bar shows when the pattern
  would realign after the next Play. The warning follows what you hear.
  A track a full cycle ahead or behind still lines up. With swing, both
  the cell and the swing pair must return to the same point.
- **Volume and equalizer**: every track has a volume slider and, behind its
  "EQ" button, low, mid and high bands of ±12 dB. The master card has the same
  controls for the whole mix. Both are also applied to WAV export.
- **Headroom and voices**: nothing is clipped before the master volume, so a
  loud mix can be brought back with the master slider. One limiter after the
  master leaves everything up to 90% of full scale untouched and bends
  louder peaks smoothly towards full scale; the speakers and WAV export
  share it. Up to 64 sounds ring at once. When more are needed, the oldest
  sound of the track with the most sounds ringing is taken over, so a busy
  track gives up its own sounds before a long cymbal is cut. A sound that is
  ringing when its track gets another sound, or is removed, fades out over
  three milliseconds, so it does not click.
- **Realignment**: the top bar shows how many beats it takes for all cells
  and swing pairs to start together again. It counts bars of the metronome while
  it is on, and of 4/4 while it is off. Click the underlined "Realigns every …"
  to open the overview and scroll it into view. Using Enter on the link
  also moves the keyboard to the heading. If the overview is unavailable,
  the link takes you to the explanation instead. With no tracks, the link
  reads "Overview needs a track".
- **Overview**: the panel below the tracks lays the pattern out over one whole
  cycle, until every track and swing pair return to the start together.
  Each track is a lane of boxes as wide as its steps last, so a triplet
  step is wider than a sixteenth.
  - On a cycle that spans several lines, tick **Follow playback** to keep the
    line you hear in view. Scroll by hand to stop following. Click the
    realignment link to return to the checkbox. Opening another pattern
    starts with following off.
  - Strokes that land at exactly the same time get a green ring, joined by a
    soft green band. A track that rests in between is spanned but not ringed.
  - A slash at the bottom of a ring marks a looser hi-hat stroke written
    with a tighter one. With both tracks up, you hear the tighter one.
    Muting it lets you practise the looser stroke on its own. Both stay on
    the page, and strokes with the same opening can sound together.
  - The heading counts the times two or more different limbs meet. A
    diamond marks a stroke involved in a conflict. Click the conflict
    count above the tracks to see the beat, tracks and steps, then step
    through the conflicts. The overview names a track and a hand, foot or
    pedal sound to choose if that clears the conflict without adding another
    anywhere in the cycle. Otherwise it suggests moving a hit. The check
    includes muted tracks. It checks simultaneous strokes and cannot tell
    how fast you can move between drums.
  - A line at the end marks where everything realigns.
  - Long cycles wrap into lines of equal length that each start on a beat. A
    step cut at the end of a line continues on the next line as a thin bar, so
    only a box with rounded corners is a stroke to play.
  - While playing, a line follows the beat. After a timing edit, the
    line waits until the beat you hear fits the new score.
  - Tracks that are muted or not soloed are dimmed.
  - Click the heading to fold the panel away.
  - "Export overview…" saves the same picture as an SVG file, dimmed for the
    mute and solo settings at that moment, with the file name as its title.
    It is a picture, not sheet music.
  - The overview and limb check wait while any track has its own tempo,
    or when one cycle has more than 20,000 steps or lasts longer than
    2,000 beats. The panel says why.
- **Open / Save / Save as**: patterns are stored as readable JSON. Save
  writes to the file the pattern came from or was last saved to, and asks for a
  name the first time. The file dialogs start in the folder of the open
  pattern and propose its name for new files. The window title shows the file name and "(edited)"
  for work that still needs saving. Opening another pattern asks before
  replacing unsaved work. Quit asks about new edits.
  - **Save** checks the pattern on disk. If it finds changes, your edits
    stay open and the file stays untouched. **Save as** lets you save a
    separate copy or replace a file you choose.
  - Syzygy writes the complete pattern before replacing the file. Saving
    creates no lock file and leaves existing locks untouched. Avoid saving
    the same pattern from two windows at once. Both can pass the check
    and the last save wins.
  - With unfinished notation, Save writes the last playable cell on that
    track and keeps the editor open so you can finish typing.
- **Picking up where you left off**. The first launch shows the example
  groove. On later launches, playback starts stopped and Undo and Redo
  start empty.
  - **Save changes** on Quit reopens the latest contents of the named file,
    including changes made outside Syzygy. If the file is missing or unreadable,
    a notice says why, the last saved copy opens as Untitled and Save asks for
    a filename.
  - **Discard changes** on Quit leaves the file alone. Syzygy tries to reopen
    your draft as Untitled, including unfinished notation and each track's last
    playable cell. The title says **Untitled (edited)** because Save still
    needs a filename. You can listen and quit again without another question.
    Changing even unfinished notation makes Quit ask again. Discard when
    opening another pattern still lets you switch to that pattern.
  - **Cancel**, or Escape, keeps the window open.

  On macOS the local copy lives in
  `~/Library/Application Support/Syzygy/last-session.json`. If a pattern or
  another unrecognized file is already there, Syzygy warns at startup and
  leaves it untouched. If it still blocks the session when you quit and
  discard, Syzygy can keep a recovery copy of the playable changes.
  If a previous copy needs moving aside, the offer to restore yours may
  wait until the following launch.
  Unfinished notation is lost. If recovery is also unavailable, the dialog
  warns that discarding will lose all the changes. Move
  the file aside to let Syzygy keep a new session.
  Use Save to keep a permanent copy.
- **System recovery**. While there are unsaved playable changes, Syzygy keeps
  a separate copy of them, at most about 5 seconds behind. If the app ends
  without asking, as after a crash, an empty battery or Quit in the Dock menu,
  the next launch offers to restore them. If you were editing a named pattern
  and decline, you return to that file. Restoring opens the edits as Untitled
  and Quit asks before closing. The copy goes once the changes are saved, undone
  or replaced by another pattern. If it cannot be written, a notice says so and
  Syzygy tries again every minute. A second Syzygy opened at the same time keeps
  no copy, says so, and leaves it to the first what the next launch starts with.
  Syzygy leaves symbolic links at either recovery location untouched. If
  `recovery.lock` is a symbolic link or permissions prevent access to it,
  Syzygy warns you and leaves the recovery copy and last session alone.
  Use Save to keep your work. Close all windows before fixing permissions
  or moving the link aside, then reopen Syzygy.
  A copy that this version cannot read, such as one from a newer version, is
  moved to `recovery-kept.json` next to it (or `recovery-kept-2.json` and so on,
  so that none is replaced) and is not offered by itself.
  If it cannot be moved, it is left alone and the session keeps its own copy
  in `recovery-session.json` instead (or none, if that one is blocked too). Once the
  blocking copy is gone, the next start offers that copy as usual.
- **Sound files in a pattern**: a WAV file inside the pattern file's folder is
  saved with a path relative to that folder, so the folder can be moved or
  shared as a whole. Any other file is saved with its full path. A relative
  path may not leave the folder with `..`. This goes for the files of tracks and
  of the sounds of your instruments. Your list of instruments belongs to no
  folder, so it has full paths only.
- **Export MIDI / WAV**: one realignment cycle, or 64 beats when the cycle is
  longer than 512 beats. MIDI sends each audible track on the General MIDI
  drum channel (10). The selected sound sets the note. For example, ride
  bow and bell send 51 and 53, and hi-hat closed, pedal chick and open send
  42, 44 and 46. Some techniques share a note. MIDI sends both hi-hat
  strokes when they coincide. How they ring depends on the receiving kit.
  WAV preserves the sounds, hit variations, hi-hat closures, volume and EQ.
  The window checks the files and prepares any missing sounds for WAV
  export first. The export then runs in the background. During a long WAV
  export, the notice shows the percentage rendered, including the last
  sounds ringing out. Wait for “Exported” before using the file. The
  export buttons wait until it is done. Once the sounds are ready,
  writing a WAV file takes only a few megabytes of extra memory, even for
  a long recording. MIDI export holds the notes of one track at a time
  and can need more memory for patterns with very many strokes.
  Both formats use a temporary file next to the destination. The new file
  moves into place only when complete, so an existing file stays intact if
  the export fails. Quitting or closing the window during an export waits
  for it to finish first. If the system ends the app
  (Quit in the Dock menu, logging out), the temporary file can be left behind.
  With every track muted or not soloed, neither export writes a file.
  A WAV file goes on after the last beat for as long as the longest sound rings
  out, and the notice says how long that is: cut it off there to make a loop.
  A WAV export stops when the sound file of a track that is heard cannot be
  loaded; muted and not soloed tracks need none.
- **Notices**: what the app has to say appears below the master controls. A
  plain one says that something worked, an orange one is a warning (a sound file
  is missing and another sound plays instead), and a red one is an error. The
  cross at the right of each dismisses it. Plain ones and warnings also go away
  by themselves after 30 seconds, errors stay.

The window follows the system's light or dark theme.

## Architecture

A Cargo workspace of six crates. Dependencies point one way only.

| Crate | Path | Role |
|---|---|---|
| `syzygy` | `crates/app` | Desktop GUI |
| `syzygy-document` | `crates/document` | The pattern being edited, undo, instruments, settings and files, no window |
| `syzygy-player` | `crates/player` | Real-time playback on the sound card |
| `syzygy-export` | `crates/export` | MIDI and WAV file contents, and the overview as a picture (SVG) |
| `syzygy-audio` | `crates/audio` | The sounds and the mixer, no sound card |
| `syzygy-engine` | `crates/engine` | Pattern logic, no audio and no UI |

Two rules shape the code:

- Musical time is exact (integers and fractions) in the pattern and the
  sequencer, so ratios cannot drift. Floats are used for the audio samples and
  for what is drawn on screen, such as the playhead.
- Syzygy renders samples without allocating, taking locks or doing I/O.
  If a device fails, subsequent buffers are silent. A separate thread
  wakes the window once so it can release the failed device.

## Resource use

**Reference workload.** These figures apply to a four-track groove with
an open hi-hat and no limb checks. The starter uses a pedal hi-hat and
checks limbs, so its resource use may differ. The measurements cover
twelve fresh launches on an M4 Pro running macOS 27.3.1, six idle and
six playing, with an unobscured 1000 × 736 point window in a release build.

| State | CPU | Memory footprint |
|---|---|---|
| Idle | 0.1% | 45–70 MB |
| Playing | 3% | 257 MB |

Most of the memory used during playback is graphics memory that macOS
holds while presenting frames. One of the idle runs averaged 1.3% CPU. In
other runs, such as those where another window covered the app for a moment,
the memory varied more and reached 278 MB, even when idle.

An idle window needs no continuous redraw. During playback, the player
publishes the position once per audio buffer. The next playhead or beat
change sets the redraw deadline. With no output, the app checks for a
device once per second.

In a separate 16-track reference measurement, rendering one second of
audio took about 0.28 ms, or 2.4 ms with volume and EQ on every track.
Use the [benchmarks](#latency) to measure a particular build.

### Latency

The app asks the audio device for a 256-frame buffer (5.3 ms at 48 kHz) and
falls back to the device's default if that is refused. The measured output
latency is shown in the top bar (7.6 ms on the built-in output of the test
machine), and the playhead is delayed by it so it matches what is heard.
Hover over the latency (or **Audio output** while it is unknown) to check
the sample rate, buffer duration and number of overruns since this output
opened. An overrun can sound like a click or a gap. Bluetooth output adds
its own delay, typically 100 ms or more.

The local timing test reports the median, 95th percentile, 99th percentile
and worst rendering time for 2,000 busy buffers. A [paced test](TESTING.md#buffer-deadlines)
separates late starts from rendering cost during edits and a WAV export. The median time to render
one must stay below a quarter of its deadline. CI and coverage runs render
the same buffers without enforcing that limit. The hardware test runs only
when requested and fails if the reported output latency exceeds 20 ms.

```bash
cargo test -p syzygy -- --ignored real_output
```

```bash
cargo bench --workspace
```

## Development

Start with the [contributor guide](CONTRIBUTING.md) and
[required checks](CLAUDE.md#done-means). CI runs on Linux. It checks
formatting, strict Clippy, documentation links, tests, the minimum Rust
version, the dependency audit and [production coverage](COVERAGE.md#command).
The coverage gate requires 100% of lines and functions.

CI cross-checks the macOS target with Clippy. On a Mac, run the same
tests locally, including the bit-for-bit audio checks. Try the native menu
and check that the window fits the screen. To exercise the audio device
and render the pictures in `crates/app/tests/snapshots`, run the ignored tests.

```bash
cargo test -p syzygy --bin syzygy --locked -- --ignored
```

### Releasing

Releases are cut with [cargo-release](https://github.com/crate-ci/cargo-release),
installed once:

```bash
cargo install cargo-release --locked
```

Commits that are not pushed yet can stay local: the release pushes `main`
together with the tag, so one push starts one CI run and one release run.
Pushing them first only adds a CI run for a commit that the release tests anyway.
The release does not wait for CI: it checks the formatting, the lints and the
tests itself before it builds, and the build with the oldest supported Rust,
the coverage gate and the audit are CI's alone, so look at them after a
release.

On an up-to-date `main`, preview the next release. This is a dry run and
changes nothing:

```bash
cargo release patch
```

Use `minor` or `major` instead of `patch` as needed. When the preview looks
right, run it for real:

```bash
cargo release patch --execute
```

It raises the workspace version, refreshes `Cargo.lock`, commits, tags
`vX.Y.Z` and pushes. The pushed tag starts `.github/workflows/release.yml`,
which runs the tests, builds a universal macOS app and publishes it as a
GitHub release. Nothing is published to crates.io. The settings are under
`[workspace.metadata.release]` in the root `Cargo.toml`.

The workflow builds the Mac app on Linux, because GitHub's Mac machines are
few and a release that waits for one can be cancelled before it starts. Rust
compiles for both kinds of Mac from anywhere; what Linux lacks is Apple's
linker, its SDK and `codesign`:

- **Linker**: clang with lld, from Ubuntu's packages.
- **SDK**: Apple's licence keeps its SDK on Apple's computers, so the build
  links against the [OSXCross Open SDK](https://github.com/tpoechtrager/osxcross-open-sdk),
  which is made from open source alone. Syzygy has no C code, so the SDK only
  tells the linker which functions macOS has.
- **Signature**: [rcodesign](https://github.com/indygreg/apple-platform-rs)
  signs the app ad hoc, as `codesign` does on a Mac.

The SDK and rcodesign are downloaded at a fixed version, and the release stops
if either file is not the one whose SHA-256 the workflow names. Linux cannot
start a Mac app, so `scripts/build-macos-universal.sh` reads the binary instead:
it has to hold both architectures, no path of the machine that built it, and
load nothing but libraries of macOS.

After a release, download the published zip. Compare its SHA-256 with the one on
the release page, check the version of the app and open it once. Note what you
tried in that app, what was only tested from source and what nobody has listened
to yet.

To try the build without releasing, start the Release workflow by hand on the
Actions page ("Run workflow"). It builds the app and keeps the zip with the
run, and publishes nothing.

The same two scripts make a release by hand on a Mac, with Apple's own tools,
should the workflow ever fail. On the commit of the tag, with a clean tree:

```bash
./scripts/build-macos-universal.sh
```

```bash
./scripts/bundle-macos.sh target/release/syzygy
```

```bash
ditto -c -k --keepParent target/release/bundle/Syzygy.app Syzygy-vX.Y.Z-macos-universal.zip
```

```bash
gh release create vX.Y.Z Syzygy-vX.Y.Z-macos-universal.zip --verify-tag --latest --title "Syzygy vX.Y.Z" --generate-notes
```

Run nothing else that builds between the first two, `cargo run --release`
included: it writes its own binary to the same `target/release/syzygy`.

## Licence

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option.
