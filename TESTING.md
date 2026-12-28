# Testing Syzygy through the next edit

Two tracks can look and sound identical. Turn a knob on one. Should the other
change? That next action can reveal a bug that a screenshot, a file comparison
and a listening test all miss.

Use the scenarios that exercise the change. The [shared guide](CLAUDE.md#done-means)
lists the required checks. Keep fixtures in temporary folders and use fake clocks,
dialogs and audio outputs for precise timing and failures.

## Before choosing types

Write down what the drummer expects to change and what must stay the same. Name
the owner of each rule. Follow creation, copying, replacement, reordering, Undo,
saving and reopening where they apply. For each boundary, say which data the
conversion preserves, normalises, derives or drops.

- Which edits travel together? Which values can share a buffer even though they
  must stay independently editable? Check cloning, equality, selection and caches.
- Which identity belongs to the track, the slot or its contents? When does each
  expire? Make invalid combinations impossible in the type where practical.
- Try two likely additions on paper, such as a new stroke and a new sound setting.
  Count the files and decisions each touches. Which omissions would compile?
  Consolidate repeated decisions before building on them. Leave future features
  for when they are needed.

## Sharing that survives a move

Start with three tracks. A and C share an instrument. B has an independent copy
with the same settings. Keep the expected groups in the fixture, independent
of the model's equality, file labels and menu code.

1. Before clicking anything, open B's picker. Only B's copy should be selected.
   Choose A's instrument. Check the edited mark even though the sound is unchanged.
   Undo the link. Turn a knob on A and check that only A and C change. Undo again.
2. Move B above A. Save and reopen. Edit each instrument in turn and check all
   three tracks by identity. Repeat through session resume with an unfinished draft.
3. In a separate case, save in an old folder with one relative WAV path and one
   absolute path into a new folder. Move the pattern so the paths now resolve to
   the same WAV. Edit, save again and reopen. The two instruments must stay separate.
4. Have a second writer change only the sharing on disk. Try to save from the
   first window. Check the warning and compare the file bytes with the second
   writer's copy.

Check the [oldest sufficient file version](CONTRIBUTING.md#add-a-kind-of-instrument)
and what happens to missing fields when defaults change. Give newer unsupported
files a read and a refused overwrite test.

For small cases, enumerate the relationships. Four tracks assigned to four
instrument labels give 256 assignments, including repeats of the same grouping.
For larger cases use reproducible property tests. Reorder the expected groups
with the tracks, then check every recipient of the edit. Keep a small regression
case for each failure.

See the [picker tests](crates/app/src/app/maker_tests.rs) and
[pattern reader and writer](crates/document/src/storage.rs).

## A control survives while its contents change

Press Listen, replace the preset before release and let the old press finish.
It must play neither preset. Try the replacement from a second panel sharing
the same instrument. An unrelated track's pending preview should survive.

With the keyboard on a surviving button, Undo once, then try two quick Undos
and Redo. Check focus and send a fresh Space. The intended button should act once
without starting the groove. Discover the enabled controls present before and
after each edit so the next button joins the test automatically. Exercise shared
controls in [Sound Lab](crates/app/examples/sound_lab) too.

## What Discard keeps

Start from a saved pattern, make a playable edit, then type invalid notation.
Try Save and check that the original file is untouched. On Quit, compare the
message with the outcome of Discard and a fresh launch. Inspect the restored
steps and the actual text in the editor.

| Situation at Quit | What to check on reopening |
|---|---|
| Session writable and write succeeds | Untitled contains the exact draft. The original file is untouched. |
| Session blocked, recovery succeeds | Restore offers the playable edits. The warning named the lost notation. |
| Session blocked, read-only recovery already matches the playable edits | Restore still has those edits. |
| Session blocked, read-only recovery is stale | Quit warned of loss. An older copy cannot supply the latest edit. |

Repeat with only playable edits. A warning about unfinished text should disappear.
Cancel Quit, change permissions or replace a file, then ask again. Also change
conditions between the check and the write. A probe cannot guarantee success.
Use the writer's destination rules for the prediction. Check the actual result
and which prior bytes survive. When a recovery offer appears, try Restore and
Discard in separate runs.

For concurrent writers, hold a lock while another writer tries, release it and
try again while a child process is running. Synchronise the steps explicitly.
Check when the resource becomes available instead of sleeping for a guessed delay.

See the [session tests](crates/app/src/app/edit_tests.rs) and
[file operations](crates/document/src/files.rs).

## From a missing WAV to the first hit

Start with a working custom WAV. Stop, remove the file and trigger a fresh load.
Check the fallback warning. Attempt a WAV export over a known file. Check the
refusal and unchanged bytes. Restore the sound without editing the pattern.

- Refuse the updated sounds once. Let the queue recover. Check that the restored
  sound reaches playback before Play, the first hit uses it and Play arrives once.
  Clear the obsolete fallback warning while preserving any later export error.
- Repeat with a device replacement during the wait, both immediate and delayed.
  The new device gets the pattern and settings, stays silent and responds to a
  fresh Play. Try Stop while the queue is full.
- Compare a complete cycle and the restart against the expected stroke times.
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

For example, changing metronome volume must change the gain while reusing the
click buffers. Changing sample rate must supply suitable buffers for the new rate.
Changing a limb can change conflict markers while leaving the samples alone.
Check retained memory after repeated replacements and release of old resources.

## Review a large change in stages

Review the model before other code depends on it. Check round trips once storage
works and measure costs once the changed paths run. Try the interface as a drummer,
including keys and the smallest window. Have an independent reviewer trace the
whole diff and combine actions in an unexpected order. Record the first wrong
observation, the test that catches it and what remains unverified.

For a release, identify the tag, workflow commit and downloaded asset. Verify the
published bytes and bundle. Report separately what ran from the package, what ran
from source and which native device or listening checks remain.
