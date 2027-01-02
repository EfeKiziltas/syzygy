# Testing Syzygy through the next edit

Two tracks can look and sound identical. Turn a knob on one. Should the other
change? That next action can reveal a bug that a screenshot, a file comparison
and a listening test all miss.

Use the scenarios that exercise the change. Most of these steps already run as
tests. If one you need has no test, add it. The [shared guide](CLAUDE.md#done-means)
lists the required checks. Keep fixtures in temporary folders and use fake clocks,
dialogs and audio outputs for precise timing and failures.

## Test both sides of a rule

Before editing, find the existing tests for the behaviour, including those in
other modules. For a repeat, check the original PR and later corrections.
Which assumption made the old tests pass? Could one shared rule or a compiler
check prevent the mistake? Use a small explicit pattern unless testing the starter.

1. For a fix, reproduce the failure on the affected revision. Find the closest
   passing case where the decision must go the other way. For a new feature,
   state both outcomes up front. Run the pair after each change to the rule.
2. Pick another operation that uses the same state. Put it between the two
   events in the test. Try the same frame and separate frames where order
   matters. Check what reaches the next consumer before the final state settles.
3. If a fix needs a guard, try removing it and making it too broad in a copy,
   one change at a time. Which assertion catches each change?

For example, check the commands sent when a refused Play can go through.
When [Mute ends a BPM edit](crates/app/src/app/input_tests.rs), the track
must get zero gain before Play. If the queue reopens while the drummer is
[holding Beep](crates/app/src/app/metronome_tests.rs), Play must go through
before release. The output can still report Stopped after accepting Play.
To check for a stray hit, render a buffer between commands.

## Choose checks by risk

Follow the changed state to its next consumer. What authorises an action,
who can confirm it and when does that permission expire? Pick the relevant
checks below. A passing test should distinguish the intended behaviour from
a plausible mistake.

| Risk | What to observe |
|---|---|
| [Input timing](#a-control-survives-while-its-contents-change) | Change the order and spacing of events. Check the first value sent, focus and the next key in both the app and Sound Lab. |
| [Discoverability](#test-the-musical-goal) | Give a drummer only the musical goal. Can they find the control and tell when the choice takes effect? |
| [Playback timing](#swing-through-the-next-edit) | Compare a fake's prediction with a rendered hit. Check the listener's frame, the row, the overview and the next redraw. |
| [Public API](#before-choosing-types) | Try to separate values that belong together. Equal lengths alone cannot establish that tracks and sounds match. |
| [New values](#try-one-more-value) | Trace a trial value through every consumer. A round trip can hide two matching errors. |
| [File protection](#what-the-drummer-sees-after-saving) | Follow every writer, including delayed recovery and shutdown. Inspect the folder and bytes after each write. [Reopen](#what-discard-keeps) and compare the result with the warning. |
| [Cost and retries](#work-that-should-stay-done) | Count preparation, delivery attempts and accepted commands separately. A few long steps can span many beats. Count shapes or frames and measure the busiest valid case in a release build. |
| [Reuse](#sample-reuse-and-release) | A [missing WAV](#from-a-missing-wav-to-the-first-hit) can still play from a buffer. Switch rates with and without an export. Distinguish reads, cache hits, skipped reads and failures before releasing data. |
| [Musical advice](#pedal-advice) | Apply it. Check all tracks through the full repeat, including hits silenced by a pedal. |

## Test the musical goal

Ask a drummer to find a triplet shuffle without naming the menu, button
or ratio. Check the offbeat against the triplet. Switch to a grid that
plays straight. Can they tell what is selected and what they hear?
Show beat three of each count-in bar in isolation. Can they tell when
to come in? Compare their answers with the [audible timing](#shuffle-and-count-in-cues).
Report who tried the task, the platform, the audio output and whether
anyone listened. An agent can check labels and rendered timing.

## Before choosing types

Write down what the drummer expects to change and what must stay the same. Name
the owner of each rule. Follow creation, copying, replacement, reordering, Undo,
saving and reopening where they apply. For each boundary, say which data the
conversion preserves, normalises, derives or drops.

- Which edits travel together? Which values can share a buffer even though they
  must stay independently editable? Check cloning, equality, selection and caches.
- Which identity belongs to the track, the slot or its contents? When does each
  expire? Make invalid combinations impossible in the type where practical.
  Remove, restore and reorder a track before another frame plays. Check that
  restoring its ID preserves its clock and a replacement gets a fresh one.
- As a caller outside the module, try to shorten one collection in a
  snapshot. In a fresh snapshot, reverse just the IDs without changing any lengths.
  A length check catches only the first mistake. Can either mismatch reach
  playback? Move a row through the model and change the mix. Check both
  [snapshots](CONTRIBUTING.md#playback-snapshots). Redraw must detect a
  reorder even at equal tempos. Alignment follows each ID. If callers can
  split the data, keep the fields private and expose a consistent view.
  Identify affected callers. Report separately whether the app can reach
  the invalid state.
- Does the engine supply each sounding step's absolute index, boundary and
  duration? Check playback, export and display against the same hand-counted
  pattern with rests. Use the nominal length for the editing grid.
- Before adding history, can an existing owner keep or move the state instead?
  Name its owner and bound. Test what survives an empty buffer, what expires
  on the next frame and what a restart clears.

## Try one more value

Before deciding what can wait, try a likely addition in a disposable copy.
Look for constants, reserved numbers and missing values as well as enums.
What will a new maintainer have to remember without a compiler error?

1. Pick a value already expressible and one that needs a new case. For
   swing, 3:1 is already 75%. A 4:3 pair puts the offbeat at 4/7 of the
   pair. Neither 57% nor an exact triplet preserves it.
2. Extend the owner first. Record where compilation stops. Resolve one
   boundary at a time until the other crates can be checked. Run each
   consumer's tests separately if one crate still fails to build. Exercise
   both directions of each conversion with the extra value. Check the
   stored representation, the published timing and the selected menu item
   against independent expectations. A round trip can hide two matching errors.
3. If an existing test passes, show that it exercised the extra value. In a copy,
   map it to an existing choice in one writer at a time. Which assertion fails?
   Record any caller that silently accepts the wrong value.

For the 4:3 trial, use [the engine's complete list](crates/engine/src/swing.rs)
in tests. Deliberately encode 4:3 as 2:1 in the file writer and then, in a
separate run, in the player's published timing. Both mistakes must fail a
test even if playback and WAV agree. See [adding a swing choice](CONTRIBUTING.md#add-a-swing-choice).

Separate a shipped defect, a risk exposed by the trial and a design
preference. Recommend the smallest safeguard now if the trial loses
meaning silently. Keep the trial feature in the copy unless requested.
If a technical constraint prevents the safeguard, give the reason and
the test that would justify revisiting it.

## Swing through the next edit

### Groove and export

1. Set the starter to 1/16 swing at 60%. Expect 52 meetings in 42 beats.
   Keep the kick straight and check for 40 meetings. Undo, redo, move the
   kick and reopen. A track fixed at the pattern's current amount must
   stay there when the pattern changes. Check the same after recovery.
2. At 120 BPM and 48 kHz, straight eighths land 12,000 frames apart. Change
   to exact 2:1 at frame 14,000. Expect the next two hits at 24,000 and
   40,000. Reverse the edit and check the pending hit at 16,000. Repeat
   with a full queue, a change of tempo and a track on its own beat.
3. Put `X..` on sixteenths with 60% sixteenth swing. A cycle lasts 1½ beats.
   Compare the live impulses and WAV at frames 0 and 19,200. MIDI starts
   are at ticks 0 and 80 at 100 ticks per beat. The next cycle starts at
   frame 36,000 and belongs only to continuing playback.
4. Compare 1/8 swing at exact 2:1 with 67% against a triplet. Only exact
   2:1 meets the last triplet. Check the limb warning, on-screen overview
   and SVG. Try an explicit four-over-one tuplet too. It stays even.

### Live edits and queued actions

5. Put a straight and a swung track on eighths. Move the swung track
   while the queue is full. At 0.6 beats with 75% swing, the straight
   track should show step two and the swung one step one. Check again
   between acceptance and the first buffer, then after publication.
6. Change swing on consecutive beats with 450 ms of latency at 400 BPM.
   Check the playhead against the spacing three beats ago. Switch swung
   eighths to two-over-one halfway through a beat. The pending offbeat
   still uses the old swing. Check allocation counts on the first frame
   of the next beat as well as when the command arrives.
7. At 44.1 kHz and 76 BPM, beat one rounds up to frame 34,816. Add a
   swung track there or bring one back from 75 BPM. Exact 2:1 plays at
   frames 34,816 and 58,026. Send the edit twice before rendering.
8. Change quarters to swung sixteenths just after a callback, with 46 ms
   buffers and 50 ms output delay. The edit is taken at 46 ms and heard
   at 96 ms. The callback at 92 ms still shows quarters. Expect the new
   grid at 138 ms. Overlap a clock read with publication and check that
   the window asks for another draw even if the cached grid was slow.
9. In case 2, remove the track at frame 14,000 and undo the removal
   before another frame plays. Check both directions through the window,
   the queue and the sequencer. An empty buffer preserves the old clock.
   A frame played without the track or a different ID starts a fresh grid.
10. Save the screen reader target for a track's swing amount. Choose a
    tuplet and send 71 to the old target. The percentage must change to 71
    and the tuplet must stay at five over four. Try a move as well.

### Tempo and output delay

11. With half a beat of the count left at 20 BPM, change to 400 BPM.
    For 46 ms buffers the window should check again within 63 ms of
    acceptance, even after a full queue. Check the first audible downbeat
    and both adjacent frames with a delay that crosses zero.
12. At 60 BPM, set one track to 240 BPM and use 60% sixteenth swing.
    At 120 MIDI ticks per beat, `.X..` starts at 9 and ends at 15.
    `X..` has gates from 0 to 9 and 24 to 30. Include the rests when
    counting the steps. Verify off before on at a shared tick.
13. Try 5,333,500 ns of output delay at 48 kHz. A change at frame zero
    of a buffer is still unheard 256 frames later. Check the next frame.
    For a seven-over-one tuplet at 400 BPM, subtract 10 ms from frame
    27,933,696 at 44.1 kHz. Expect step six, counting from one.
    Scale swung eighths from 300 to 120 BPM. At beat 1.2 the next change
    with 60% swing is 120 ms away. Check the playhead and the redraw.
14. At 48 kHz with 100 ms of delay, change from 120 to 240 BPM at
    frame 20,400. Expect 0.65 beats immediately and 0.75 after another
    2,400 frames. Try 120 to 60 at frame 18,000 and expect 0.55. Check
    the redraw deadline with no tracks too. Rejoin a master at the same
    rate but a different beat and check the old phase until the change
    arrives. Count across zero and cancel a count with clicks in flight.
15. Send a new tempo every 256 frames. Check the first unheard change,
    then exceed the ring capacity, check the fallback and let it recover.
    Repeat with sound, volume, EQ, strokes, moves and a tempo edit undone
    before rendering. These must leave the earliest transition intact.
    At a fractional step boundary compare the playhead with the actual
    impulse on both sides, with the onset rounded each way. At 400 BPM
    and 1/1024 beat per step, sum the impulses through each listener
    frame at 4 kHz. At 3 kHz check both strokes on the first frame
    after a count. At 760 Hz, switch 1/512-beat steps to scaled 75%
    eighth swing at frame 57. Compare the preview of frame 114 with
    its four impulses and the delayed reading. Both must end at step
    index 513.
16. Refuse a shorter grid or faster independent tempo at the end of a
    count, then accept it during playback. Check the first redraw and
    alignment. Undo before acceptance. Split the arrangement and master
    tempo across buffers, including two equal lengths in master beats
    that mean different local grids. Turn off a three-beat count at −2.5
    beats. Expect “Last bar · 1” during a refusal and until it is heard.
    Refuse a seven-beat bar before cancellation too. On acceptance check
    the old click, the next click and the downbeat through output delay.
    Let cancellation reach the callback between two reads in one UI frame.
    At the downbeat send a rate edit just before and just after the queue
    drains. Undo before rendering, then repeat with a real buffer between
    edits. Check the warning against the published phase through a refused
    rejoin, a forced resend of the same BPM and the next Play.

### Document and track identity

17. Save the screen reader target for 60% pattern swing. Open a pattern
    at 65% and send 71 to the old target. The new pattern must remain at
    65% and unedited. Repeat for tempo, master volume and EQ, including
    reopening the same file. Check fresh input, Undo, Redo and the
    identity of the metronome switch. Keep a queued master EQ change
    through a resize from 1,000 to 820 points and back in the same file.
    With a connected output and playback stopped, check the painted EQ
    on the first narrow frame. Show tuplets and Own tempo while a BPM
    edit or length button press is in flight. Check the original track.
18. Give a track an explicit ID equal to another track’s default. Put the
    newcomer above and below the surviving track, then move both tracks.
    Check that each old clock and voice follows at most one row.
19. Play two `X...` sixteenth cells at 120 and 240 BPM. After half a
    second, set the second to 120. Both playheads and hits coincide,
    so no restart warning should appear. Repeat with five steps or
    start at 180 and expect the warning. Test an odd cell whose swing
    pair has yet to repeat. Change its length with audio in flight.
20. Remove an independent track for a buffer and restore it mid-beat.
    With 100 ms delay, the first publication must already announce its
    first audible frame. Check the warning one frame before and on it.

### Grid changes and MIDI resolution

21. At 120 BPM with 100 ms of output delay, lengthen `X...` on
    sixteenths 525 ms after Play. After another 80 ms the listener
    hears the first step of the old repeat. The first square should
    light up, then the fifth 20 ms later. Check the requested redraw.
    Shorten `...X` while its fourth step is in flight. No remaining
    square should light up for that step. Repeat with swing and with a
    full queue. Check one sample before the change and on the change.
22. At beat 0.6 change `X...` from eighths at 75% swing to four over
    one. The row stays on the accent while the old beat plays. Hide
    the overview line until it can agree with the row, then check it
    returns. Try rejoining the master at a different rate and again
    at the same rate with a different phase.
23. Set sixteenths to 60% eighth swing at 216 BPM over a 120 BPM master.
    The steps occupy 1/6, 1/6, 1/9 and 1/9 of a master beat. Check the
    MIDI header for 108 ticks per beat and starts at 0, 18, 36 and 48.
    In a copy, use only the first or the second pair to pick the tick
    rate. Each change should fail this check.

### Shuffle and count-in cues

24. With eighths `Xx` at 60 BPM and 48 kHz, choose 1/8 shuffle. Expect
    the offbeat on frame 32,000, compared with 32,160 at 67%. Choose 1/16
    shuffle. The offbeat returns to 24,000 and “Straight on this grid”
    appears. Switch to sixteenths without reselecting shuffle. The hint
    goes away. Try Follow pattern and a track override. At minimum width,
    capture a [reader click](crates/app/src/app/keyboard_tests.rs) on
    “Track 1 longer cell” before the hint appears.
    Deliver it after the hint appears. Only that track should gain one step.
25. With two bars of four, check beat 3 of each bar. Expect “Count-in 3”
    then “Last bar · 3”. With one bar, start at “Last bar · 1”. In both
    cases the first downbeat after the count reads “Beat 1”. Use the
    audible bar length in case 16, even while the control differs.

## Sharing that survives a move

Start with three tracks. A and C share an instrument. B has an independent copy
with the same settings. Give the tracks distinct playable cells so you can
recognise them after reopening. Files do not store `RowId`. Keep the expected
groups independent of model equality, file labels and menu code.

1. Save and open B's picker. Before choosing, check that only B's copy is selected.
   Choose A's instrument. Check the edited mark even though the sound is unchanged.
   Undo the link. Turn a knob on A and check that only A and C change. Undo again.
2. Move B above A. Save and reopen. Find each track by its cell. Edit each
   instrument in turn and check all three tracks. Repeat through session resume
   with an unfinished draft, identifying tracks by their last playable cells.
3. In a separate case, put the WAV of A and C in the pattern's folder and give B
   a WAV of the same name from another folder. Keep all other instrument
   settings equal. Move just the pattern into B's folder and open it. Both
   paths now lead to the same WAV. Change only the tempo, save while the
   instruments are still identical and reopen. Add a sound on A. It must appear
   on C and leave B alone. Repeat through session resume.
4. Have a second writer change only the sharing on disk. Change the tempo in
   the first window and use **Save**. Check the warning and compare the file
   bytes with the second writer's copy.

Check [file version selection](CONTRIBUTING.md#choose-a-file-format)
and what happens to missing fields when defaults change. Check that opening a
newer unsupported version fails. Repeat step 4 with the second writer replacing
the open file with that version. Ordinary Save must protect it. **Save as** can
explicitly replace a file. Check the original bytes and the unsaved edit
after a failed Save, then reopen the copy written with Save as.

Check a maximum-length name and links in both directions between a pattern
and a recovery file. Export must leave the recovery copy readable too.
Make the data folder searchable by name but unreadable as a list. Add
a link after choosing an export destination, before the worker writes.
Point a saved pattern name at a different recovery copy before reopening.
Restore must offer the interrupted edits. Discard must show the saved
snapshot. Neither choice should keep the link as a Save destination.

With a named pattern open, point the recovery name at it. Edit the tempo
and try Save. Compare the song bytes immediately, after the five-second
copy delay and after a system Quit. Undo before and after the delay.
A link cannot supply the old draft. Check the warning and next retry.
An unchanged read-only copy can still supply it after Undo.
Replace an existing copy with a link and discard the edits. Leave
the link and its target alone. Repeat with the fallback name, including
a launch with no primary copy. Check Restore and Discard after each failure.

For small cases, enumerate the relationships. Four tracks assigned to four
instrument labels give 256 assignments, including repeats of the same grouping.
For larger cases use reproducible property tests. Reorder the expected groups
with the tracks, then check every recipient of the edit. Keep a small regression
case for each failure.

See the [picker tests](crates/app/src/app/maker_tests.rs) and
[pattern reader and writer](crates/document/src/storage.rs).

### What the drummer sees after saving

Inspect the folder after success, failure and Quit. Check both the normal
view and hidden files. Keep every destination inside the temporary folder,
including paths where a save should fail.

1. In a fresh folder, save `groove.json`, edit, save again, then use
   **Save as** for `lesson.json`. Quit and reopen. Check both patterns.
   Show hidden files with **Command-Shift-Period** in Finder. Expect only
   the two patterns apart from Finder's own files. Restore the previous view.
2. Hold `groove.json.lock`. Use **Save as** to write `groove.json`, edit
   and use **Save** on that same file. [Both saves](crates/app/src/app/document_tests.rs)
   must succeed and leave the lock untouched. Repeat separately with
   `.groove.json.lock`. Try a failed save and a maximum-length name.
   Check for stray locks and temporary files.
3. Change the pattern on disk before **Save**. Check the warning, the edit
   and the other writer's bytes. Try a broken file too. Remove the file and
   Save should recreate it. **Save as** may replace an explicitly chosen file.
4. Pattern saves do not lock. A second write after the check can be lost.
   In the [atomic write test](crates/document/src/files.rs), finish a second
   write before the first rename. Expect one complete file after each rename.
   Simultaneous saves of the same pattern are unsupported.
5. Keep a reader open on the original across **Save** and again across
   **Save as** to the same path. The old handle should still read the old
   bytes. A new reader should see the new tempo. In a copy, replace the
   atomic write in [`save_document`](crates/document/src/storage.rs) with an
   in-place write. Verify that the open reader assertion fails for each command.

### Locks for shared instruments and recovery

Hold the lock on the [instrument list](crates/document/src/instrument/shelf.rs)
or [Sound Lab kit](crates/document/src/instrument/kit.rs) through comparison
and rename. Try saving from another window. Check the busy message and
unchanged bytes. Release the lock and retry. Repeat with a write-only lock
and, where supported, a read-only lock. A lock failure must stop the write.
An alias must use the target's lock. Include the leading dot when checking
the name limit. On volumes that equate Unicode spellings, try a linked
library whose target is 242 copies of `a` followed by `é.json`. A single
`é` and an `e` with a combining acute accent give 249 and 250 UTF-8 bytes.
The length fallback can select different locks. Verify exclusion on that
volume before claiming it works. A long parent path alone must never
change the choice of lock.

With a draft on disk, try a read-only, write-only and inaccessible
`recovery.lock`. A second window must warn, offer no draft and leave
recovery and the last session untouched even after Save and Quit. Restore
access, close the first window as if it crashed and reopen the draft.
Also try a read-only folder with a draft and no lock. The draft must
still be offered. Try linked lock files with both present and missing targets.
Refuse the shared instrument save or warn and leave recovery alone.
Remove the link and check the draft can still be offered.

## A control survives while its contents change

Use two audible tracks sharing an instrument and a third with its own sound.
Count preview requests separately from the groove as in the
[preview tests](crates/app/src/app/hearing_tests.rs).

- While playing, delay a Listen click until the preset in that slot changes.
  Try the change from either panel. The stale click must trigger no preview.
  Check that a fresh Listen triggers exactly one on the intended track.
- In a separate run while playing, have the queue refuse Listen on the third
  track. Replace the shared preset before the retry. Once the queue recovers,
  the third track's request should still play once.
- While stopped, changing the preset itself should preview the new sound once
  on the edited track. A new preview can replace one still waiting.

Start with 100 BPM. Release the mouse on the field and deliver the first
digit of 170 in that same frame. Repeat with a one-frame gap and with an
immediate pointer move. Check 170 on screen and in the first tempo sent
to the player before Play. Try 71
on Own tempo and both swing percentages, then 11 beside the volume slider.

Batch a click, a paste of 137 into BPM and Open. The unsaved edit must
leave Open pending before the file picker appears. Repeat with the field
already focused. Separately, open a different pattern with Play and Space
queued on the old one. Try Space held and released. Neither should start
playback. A fresh press should play once. See the
[input tests](crates/app/src/app/input_tests.rs).

Finish typing a number with a screen-reader click or a press and release
in one frame. Mute and the number each take one Undo. Play starts with
no extra hit. Listen plays once, also in Sound Lab. Repeat before Quit,
during a device change and while opening a pattern. Check the first
fresh action as well as a delayed click from a disabled control.

Run the same sequence with Play already refused. Reopen the queue when
the click that finishes typing BPM is due. Try Stop and Mute by reader,
then with the mouse down and up together and in separate frames. Stop
must cancel Play. For Mute, the new tempo and zero gain must reach the
player before a single Play. Render a buffer between commands to detect
a stray hit. Release a previous click in the same frame as the new press.

Repeat Stop in Sound Lab. A refused Stop still has priority.
Finish a lab save between pressing and releasing Stop, and between
capturing and delivering an enabled Stop by reader. Both must still work.

Hold down Beep in the metronome sound menu while Play waits for queue space.
If the queue reopens while Beep is still held, expect Play before release
and the new sound setting on release. If it reopens in the release frame,
expect the setting before Play. In both cases Play reaches the queue once
and no extra preview sounds during the count-in.

Capture both clicks and numeric adjustments while Quit covers the
editor. Cancel, then deliver them. Check tempo, swing, master and track
levels, EQ, Mute and Remove. In Sound Lab try a knob and In the groove
after Keep editing. Confirm the draft and settings survived, then try
a fresh action on each control. Check focus after cancelling by moving
the interrupted knob with an arrow key. Return to Duplicate with Enter
and count the sounds. Repeat with the overview folded
and on the second conflict. Check the fold and selected conflict both
behind the question and after Cancel.

Test raw mouse events separately from accessibility actions. Commit a
number as a button moves or becomes enabled. Check which command actually
ran and which file changed. Press the same slider and drag across another
track. Undo should restore the typed number first, then its previous value.
Queue Save As then Open behind the press. Check the dialog order and read
the saved pattern back. Repeat with a held Space across Open.

Make two undoable edits while stopped. Focus a surviving button. Try one Undo,
then in separate runs two quick Undos and Undo followed by Redo. Check focus
and send a fresh Space. The intended button should act once without starting
the groove. Discover the enabled buttons present before and after each edit so
new buttons join the test automatically. Exercise shared controls in
[Sound Lab](crates/app/examples/sound_lab) too.

## What Discard keeps

Test **Save** separately. Open a pattern, change `X..` to `Xxx`, then append
`?`. Save. Read the file back and check for `Xxx`. The warning should name
the affected track. The editor should still show `Xxx?` and the edited mark.
The saved playable cell no longer needs a recovery copy.

For **each Discard case**, start again with a saved pattern. Make a playable
change, then add invalid text. Leave both edits unsaved. On Quit, compare the
warning with what happens after Discard and a fresh launch. Check the playable
steps, the actual text in the editor and the unchanged original file bytes.

| Situation at Quit | What to check on reopening |
|---|---|
| Session writable and write succeeds | Untitled contains the exact draft. The original file is untouched. |
| Writable folder, unencodable sample path on Unix, no usable recovery | Quit warned of loss. The previous session and saved file survived. |
| Session blocked, recovery succeeds | Restore offers the playable edits. The warning named the lost notation. |
| Session blocked, read-only recovery already matches the playable edits | Restore still has those edits. |
| Session blocked, read-only recovery is stale | Quit warned of loss. An older copy cannot supply the latest edit. |
| Folder read-only, neither copy has the latest edit | Quit warned of loss. At most an older draft or copy returns. |

Repeat with only playable edits. A warning about unfinished text should disappear.
Cancel Quit, change permissions or replace a file, then ask again. Also change
conditions between the check and the write. A probe cannot guarantee success.
Use the writer's destination, encoding and size checks for the prediction.
Try an [oversized session](crates/document/src/storage/session.rs) alongside
an ordinary draft with invalid notation. Asking alone must never replace a file.
Recheck at write time. Check the actual result
and which prior bytes survive. When a recovery offer appears, try Restore and
Discard in separate runs.

For shared instruments and recovery, check that a second writer sees a busy lock. On Unix,
use `FileLock::inherited_handle` in a unit test to model a child holding the same
handle. Drop the lock guard and try again with that handle still open. The
second writer should acquire the lock immediately. This avoids timing guesses.

See the [session tests](crates/app/src/app/edit_tests.rs) and
[file operations](crates/document/src/files.rs).

## From a missing WAV to the first hit

Use an audible track with a custom WAV and a hit on the first step. Stop,
remove the file and reopen the saved pattern to trigger a fresh load.
Check the fallback warning. Attempt a WAV export over a known file. Check the
refusal and unchanged bytes. Restore the sound without editing the pattern.

- Set the fake queue to refuse the updated sounds once, then press Play. Let it
  recover. Check that the sound arrives before Play, the first hit uses it and
  Play arrives once.
  Check that the obsolete fallback warning clears and the export error remains.
- Repeat with a device replacement during the wait, both immediate and delayed.
  The new device gets the pattern and settings, stays silent and responds to a
  fresh Play. Try Stop while the queue is full.
- Compare a fresh WAV export and one live cycle against expected stroke times.
  Use a short known sample, matching rates and a common start for live and WAV
  comparisons. Allow for PCM conversion and the exported tail. Check the first
  hit of the next live cycle separately. Check MIDI note, strength and timing,
  and compare conflict markers on screen and in the SVG.

See the [playback](crates/app/src/app/playback_tests.rs) and
[export](crates/app/src/app/export_tests.rs) tests.

## Work that should stay done

For each expensive read, allocation, synthesis, calculation or upload on a
repeated path, name the thread, owner, lifetime and inputs. Count work during
first use, an idle frame, a drag and a refused command. Change each input alone,
then change an unrelated setting. Check the delivered result alongside the count.

### Sounds that finish after another edit

Hold the [synthesis job](crates/app/src/app/synthesis_tests.rs) past the
last timed repaint. Finish it with no further input. Check one wake, the
first delivered mix and one Play. Repeat while minimised, with a pending
menu Stop, a full queue, a close decision and a replacement device.
A blocked start must neither play nor keep waking a hidden window.

Change two sounds in turn so that every result is only partly useful.
Count retained files and jobs **before** the mix settles. Go back to the
ringing voice and compare the actual shared buffers. While waiting, mute
a moved row, stop the click during count-in and open a muted pattern with
a louder master. Neither the old row nor the outgoing groove may get louder.

Check the [rendered samples](crates/player/src/player.rs) as well as command
order. Try a fresh device and a used one, an immediate switch and a wait for
silence. Change both gain and EQ. Check the first hit, the outgoing peak and
the last sample of the fade. Count allocations and frees through the swap.

Minimise with Listen pending, then refuse the mix and the strike separately.
Check that a failed write re-enables Play without replaying a blocked press.
In [Sound Lab](crates/app/examples/sound_lab/window_tests.rs), switch sides,
change the backing and finish a save on either side of Listen.

Measure cold, warm and rapid edits separately. Report window work, time
to a usable mix and callback deadlines under concurrent synthesis. A fast
dispatch alone says nothing about when the first hit reaches a drummer.

### Two consumers of a finished sound

Finish a playback job inside the WAV file picker. With matching designs
and rate, count zero extra builds and check both the file and first hit.
Change one sound, switch rate, leave the job pending, disconnect it and
remove a required file in turn. Playback still owns unfinished work,
failure and other rates. Export still checks files and protects an old take.

For [WAV progress](crates/export/src/wav.rs), count whole chunks from the
first beat through the tail. Vary chunks per percent in both directions.
Dismiss the notice, then Quit during a second export. Fail the last write
or replacement. Only the final result may announce success or let Quit
finish. Check that progress cannot obscure that result or reopen a notice.

### Queue pressure

For [Play and its retry](crates/app/src/app/playback_tests.rs), edit a cell,
change the tempo and press Play in the same frame. Refuse the arrangement.
On the next pass accept the arrangement but refuse the tempo. Reopen the
queue 1 ms before the Play retry is due. Expect only the new tempo on
that pass, then one Play at the deadline. Repeat with Stop while Play
waits and expect no Play. Count snapshots, builds, attempts and accepted
commands separately. Expect one final snapshot and at most one arrangement
build per pass. Never resend an accepted part just because another failed.

### Which edits require new work?

Changing metronome volume must change the gain while reusing the
click buffers. Changing sample rate must supply suitable buffers for the new rate.
Changing a limb can change conflict markers while leaving the samples alone.
Change only a MIDI note. Read back the new note from the file and check
that playback and the overview drawing were reused. Then change a step
and check that both respond.

### Pedal advice

Test pedal advice against both feet and sticks throughout the cycle. Try
ride `X.` and open hat `XX` on the right hand, snare `X.` and open edge
`.X` on the left. A chick would free the hand on step one but silence
the edge on step two. Change just the edge to closed and check that
the compatible pedal choice returns. Apply the advice and listen for
the other track as well as checking the conflict markers.

### Sample reuse and release

Remove a track while its WAV rings and the queue is full. Export the
remaining tracks. Undo before the removal is accepted. The old sample
must finish without another file read. Repeat without Undo, accepting
the removal or losing the device, and check that the sample is released.
Reconnect at several rates. Count retained files and disk reads. Remove a
WAV, switch rates and switch back. The previous buffer should still play.
At 44.1 kHz export a WAV first, disconnect the source, then switch to
48 kHz and back. Repeat without exporting. Also select another sound of
the same instrument for a trip to 96 kHz and back, then reselect the WAV.
Compare the original samples and read counts. Export must still refuse a
missing audible file. Restore the file at a new rate and press Play. Repeat
with a reread before pruning and check that old rates no longer accumulate.
Keep the buffers still used for WAV export.

### Buffer deadlines

Run these separately on a quiet machine without coverage. Both use the
player callback without opening a device.

```sh
cargo test --release --locked -p syzygy-player a_busy_buffer -- --nocapture
SYZYGY_PACED=1 cargo test --release --locked -p syzygy-player paced_buffers -- --nocapture
```

The first renders straight sixteenths back to back. The second schedules
2,000 stereo buffers of 256 frames at 48 kHz. Half of the 16 tracks use
an independent tempo and eighth shuffle, the rest use sixteenth swing.
Change a fader every third buffer and tempo every 25. Stop for one buffer
in every 50. A worker encodes a 512-beat WAV from the original mix in memory.
Without `SYZYGY_PACED`, the test uses 100 buffers and an eight-beat export.

Compare the median, p95, p99 and worst callback time with the 5.33 ms budget.
A missed deadline includes both the delay before starting and the rendering
time. Either cost can exceed a whole period, or both can contribute.
Report late starts and slow renders separately. Check the number and timings
of callbacks that overlapped the export. Start delay includes preparation
of commands, previous callbacks and scheduling. A shared runner can pause
the process, so the paced test checks output and transport without a timing
threshold. Measure allocations separately from timings.

Count consecutive misses as one episode until a buffer meets its deadline.
Report the longest run and how often the first callback of an episode was
already a whole period late. One long pause can delay many buffers.

For a matched comparison, run the [preparation example](crates/app/examples/prepare_sounds.rs).

```sh
cargo run --release --locked -p syzygy --example prepare_sounds
```

It sends 14 identical Ride brightness edits per run through the player
queue, preparing on the caller or a worker. It repeats both with a
512-beat WAV encoding and reverses the order. Each run has 750 scheduled
callbacks. Compare whole-run medians for caller work (excluding the wait)
and time until the mix is queued. Check how many edits and callbacks the
encoder actually overlapped. Separate these measurements from painting,
device latency and the first audible hit.

Repeat paired runs before drawing conclusions. Extra CPU load and moving
the same work to another thread answer different questions. Before changing
scheduling or buffer size, repeat on the same physical output at the same
rate and actual buffer size. Include playback alone and Sound Lab comparisons.
Record device overruns, first audible stroke and responsiveness separately.

### Following a long cycle

Use a cycle longer than the list can show. Try both window sizes with
scroll animation enabled. Check the last line and the first line on
either side of a repeat with output delay. Only move when the audible
line leaves the view. Scroll by wheel, drag and a click above the thumb.
Focus a visible editor or conflict button before the next line. Each
should give control back to the drummer. Re-enable Follow, open another
pattern and deliver a delayed click from the old one.

Vary output latency within one displayed tenth of a millisecond and across
it. Count allocations just for preparing the text. Change the sample rate,
buffer and overrun count separately. Check the tooltip and screen reader
description before the first buffer, on replacement and on device loss.

### Playhead cost

When stopped, let tails finish and vary latency without publishing the
same clocks again. Edit the grid and check the first new publication.
Check retained memory after repeated replacements and release of old resources.

Use `cargo bench -p syzygy --bench frame -- published_swung_frame` for
the cost of reading the player, matching tracks and finding playheads
and the next redraw. The second case reverses the rows while the output
still plays the old order. Check the heard steps and deadline before
timing. Keep separate figures for drawing and tessellation. If the
workload changes, give it a new benchmark name.

## Passing work to another reviewer

Give the reviewer the goal and pinned revision first. Ask them to vary one
assumption or try a caller outside the fix before comparing findings.
Check suggested fixes against both cases, even if a reviewer tried the patch.

- Give concurrent copies separate `CARGO_TARGET_DIR` paths. Check which
  crates Cargo rebuilt, especially with archives and identical crate versions.
  Confirm expected compiler errors point to the intended change.
- Give the steps or test filter, expected and actual results and revisions.
  Link the commit or include an unpublished probe inline so another workspace
  can reproduce it.
- Call a failure a regression only after running the same case on an earlier
  revision. State when the comparison is missing.

After further edits, rerun affected checks. Compare the PR summary and known
limits with the final code. Label results that still belong to an older commit.
Carry forward open findings and their acceptance tests. If a later review
corrects a claim, say which observation settled it.
