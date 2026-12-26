# Working on Syzygy

Syzygy is a Rust drum machine for practising polymetry and polyrhythm. Start
with what a drummer should see, hear or be able to do.

Read and follow [CLAUDE.md](CLAUDE.md) for Rust style, crate boundaries,
real-time audio safety, tests, reviews and release permissions. See
[CONTRIBUTING.md](CONTRIBUTING.md) for settings, sounds and file versions.
Apply the checks below to the paths the change affects.

## Before editing

- Identify the base and head under review. Read the whole diff, including
  moved code, tests and callers. Preserve unrelated work.
- For each changed behaviour, name an observable result and one plausible
  mistake that would break it. For a refactor, name what must stay the same.
  For a bug, reproduce it first and check why the test fails.

## Check the design

- **Trace the callers.** Search the workspace for each changed public entry
  point, mode and helper. Count production callers, including Mac-only paths,
  separately from tests and examples. If only tests use a path, check the
  documented API before removing it. Test the entry point the app uses.
- **Find who decides.** Follow a rule through every caller. If several flags
  always travel together, see whether one type can express the valid choices.
  Keep the decision in one place. A frame may need to capture state early
  even when the scheduler decides later.
- **Try one more setting.** When changing how settings are validated, add a
  temporary field in a separate copy. Give it a limit in the reader alone.
  Can a writer still produce a file the reader refuses? Save and reopen a
  pattern and session at the limit. One step beyond it, check the error the
  drummer sees and verify that both previous files remain byte-for-byte intact.

## Prove the tests can catch the mistake

- Establish the starting state. A test for hiding an overview must first show
  it was visible. Derive expected results independently. If both sides of an
  assertion call the same mixer, check the actual output against known values.
- In an isolated copy, break each new, changed or moved rule one at a time.
  Invert a condition, omit a call, swap two values or move a read across a
  retry. Confirm the intended test ran and failed for that reason. Restore
  the clean version between attempts. Count only test failures that explain
  the mistake. Exclude compile errors and filters that ran zero tests.
- Record which test caught each fault. For a surviving change, add a focused
  assertion, explain why the result is equivalent, or report the gap. State
  what you sampled if the check was partial.

## Follow the affected paths

- **Notation.** Compare neighbouring accents, strokes, ghosts and rests at
  practice tempos. Try `X.g.x.gg` with a 40 BPM master and a 120 BPM track
  playing sixteenths. Check the narrow drawing threshold and both sides of
  it in both themes. A rest must stay visible and less prominent than a ghost.
  Inspect the final image with focus and the playhead on a rest and a stroke.
- **Timing.** Exercise the [audio command states](CLAUDE.md#audio-commands)
  with the fake clock and output. Use `Queue::FullAfter(1)` to accept one command
  and refuse the next. Try Play accepted immediately and on retry. Hold back
  the first buffer, then publish it mid-frame. Check the next frame and the
  idle wake time without mouse input.
- **Replacement.** Try a pending click and a pending track stroke separately.
  Free space in the original queue and expect one preview. Replace the output
  instead and expect the settings followed by silence. Repeat with a different
  sample rate.
- **Sound.** Compare playback and WAV through their real entry points. Try a
  missing sample muted, audible and restored. Check timing, ring-out, warnings
  and whether a refused export preserves the previous file.
- **Performance.** Use the [repeated work checks](CLAUDE.md#repeated-work)
  even when a feature leaves the audio callback untouched. Compare the same
  workload, sample rate and build profile. Report the thread, operation,
  repetitions, units and result before and after. Separate allocation totals
  from peak memory, CPU and GPU time, and audio latency.

  For example, prepare the metronome once, then vary only volume. Measure
  `AudioLink::send` with `allocation_counter::measure` and check each delivered gain
  outside the measurement. Force a refusal and measure the retry separately.
  In a scratch copy, bypass reuse. Restore it and omit each key input in turn.
  The tests should catch both needless work and stale samples.

## Before handing back

Run the checks under [Done means](CLAUDE.md#done-means) and the
[coverage command](COVERAGE.md#command) for code changes. For visual changes
also run `cargo test -p syzygy --bin syzygy --locked -- --ignored snapshot`
with `UPDATE_SNAPSHOTS` unset. Inspect differences before changing references.

Review the combined diff after the last fix. For each changed rule, be able
to name its owner, the observable result and the check that would catch a
regression. Flag any rule for which the evidence is missing, even at 100%
line and function coverage.

Report the revision, checks run, remaining risks and untested paths. Distinguish
native macOS and listening checks from cross-compilation and virtual audio.
When a reviewer finds a miss, identify the assertion or design check that
would have caught it and strengthen that check where it belongs.
