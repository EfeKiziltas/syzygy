# Working on Syzygy

Syzygy is a Rust drum machine for practising polymetry and polyrhythm, built with egui for macOS first. Start
with what a drummer should see, hear or do. Keep the steps short, use plain words and write in British English.

- [App, architecture and releases](README.md) · [Sounds, settings and file versions](CONTRIBUTING.md)
- [Choose tests by risk](TESTING.md#choose-checks-by-risk) · [Coverage command and exclusions](COVERAGE.md)

## Before every change

Pin base and head. Check the full diff and preserve unrelated work. State what must stay true.
[Pick contrasting cases](TESTING.md#test-both-sides-of-a-rule) and trace two likely additions before choosing types.

1. **Ownership.** Give each rule and its state one owner. Can callers split fields that must stay together?
   Trace every caller. Use the same rule to predict the result and carry out the action.
2. **Duplication.** Reuse one definition, as sliders and files do with `knobs` for names and ranges.
3. **Extension.** [Try one more value](TESTING.md#try-one-more-value). Prefer code where the compiler flags each place to change.
4. **Dependencies.** engine ← audio ← export ← document ← app, and audio ← player ← app.
   Only the player knows the sound card. Keep sound out of the engine and windows out of the document.
   Question new dependencies. Tests fake the clock, dialogs and output through `Host` and `AudioOutput`.
5. **Simplicity.** Avoid speculative abstractions. Judge a file by how many jobs it does.
6. **Repeated work.** Trace a slider drag, an unchanged frame and a full queue. Which inputs changed?
   Justify the work they trigger. Count builds, delivery attempts and accepted commands separately.

Fix the cause where the rule lives. For a recurrence, read the previous fix and its tests.
Identify what escaped them and propose the smallest structural change that prevents it.

## Rust, as it is done here

**No panics**, even in tests. Never use `unwrap`, `expect`, `panic!` or `list[i]`.
Use typed errors (`thiserror`), `get` or types that rule out the invalid case.
Fallible tests return `Result<(), Box<dyn Error>>` and use `?` and `ok_or`.

**Make omissions fail to compile.** If all fields matter, destructure by name, mark intentional omissions with
`_` and leave out `..`. Where new variants need a decision, use `match` without a catch-all. Build complete lists
of unit variants with `all_variants!`. `dead_code` can miss exported variants and those constructed elsewhere.

**Use stable identities.** Equal settings can belong to independent copies. What survives replacement?
Carry `RowId` across delays. Use `Model::place_of` for moves and removal. Recheck the target before acting.
Undo can change the draft in the same sound slot. Preserve identity across temporary absence. Remove, restore,
replace and reorder an ID before processing advances. Try a new ID and restore after a frame. Delayed actions
survive neighbours appearing and resizing but expire with their document. Reopen the same file and test adjacent controls.

**Let the type hold the rule.** Validate once at construction, as `Tempo::new`
does. Prefer an enum for flags that change together or when a third case is near.

**The engine owns musical timing.** Beats and steps are exact fractions (`Beats`,
`StepDuration`). Preserve absolute step indices when filtering rests. Use actual
boundaries and durations for playback, export and display. Nominal duration describes
the editing grid. Check phase over full cell and swing cycles. Use floats only for display and final sample positions.

**The audio callback never allocates, frees, locks, logs, panics or touches a file.**
Send finished values through `retired` for disposal elsewhere. Keep the Clippy
restrictions in audio, player and engine. Test each new command for allocations.

**Derive changes from the model.** Undo, title, audio and recovery follow from
comparisons. Compare a whole value such as `Tracks` and derive the result from that
same value (three paths in `ui.rs`). Model equality includes who shares the next edit.

**Keep lints active.** For a false positive, put `#[expect(…)]` on the smallest item
with a `reason` unless the preceding line explains it. Comments explain behaviour and
intent, never what the code already says. Leave change history to commits.

**Challenge every additional history.** Identify its owner, lifetime, what invalidates
it and the memory bound. Can existing state move or be reused? Test the first change,
several changes before processing and the first frame that makes the old state obsolete.

**Separate preparation from delivery.** Trace window work too. Name each costly result's owner, lifetime
and inputs across consumers. Bound retention across devices. Volume edits reuse clicks at the same sound
and rate. In a copy, bypass reuse, then restore it and omit each key input in turn. Catch extra work and
stale results. [Compare equal work](TESTING.md#buffer-deadlines) and check what actually overlapped.

**Waiting, accepted, reported and audible are distinct.** Stopped can follow acceptance of Play.
Never retry accepted commands. Retry only on a full queue while still wanted. Stop takes priority.
A replacement starts silent with current settings and pattern. Discard all old Play requests and previews.
Keep accepted rates across resends. Drain between commands and UI reads. Check labels against audible clicks.

### egui

- Request a repaint when a click changes what the next frame will show.
- Only the last scroll request counts. Cards and handles return what they need
  in view. `focus::scroll_list` decides once per frame.
- Use `RowId` and `SoundId`. Edits keep focus and selection on surviving controls.
  Replacing a preset retires old actions. Use `focus::pass_to`. Discover surviving controls in tests.
  Check the first fresh key after Undo or reconnect. Test numbers by dragging and typing.
- Test both `by_key` paths with mouse, keys and screen reader. Vary selection. Replay disabled clicks after enabling.

## Tests

- State the setup, observable result, how to break it and what must survive a refactor.
  For a fix, see the test fail for the right reason. Derive expected values independently.
  Check the exact error, conflict or stroke, affected tracks and what must stay unchanged.
- **Files.** Use `tempfile` and fakes. Leave user files, devices and folders alone. Give data one fault.
  Try another writer before Save and between check and write. [Inspect the folder](TESTING.md#what-the-drummer-sees-after-saving).
  Test aliases both ways, even on resume. Reopen and edit independent equal copies and shared copies.
- **Workflows.** Follow [TESTING.md](TESTING.md) across components. Run contrasting cases together.
  Combine features and failures. Check UI promises against outcomes. Try the next action, vary relationships and test round trips.
- **Layout.** Test scrolling with `glide` at `OPENING_SIZE` and `MIN_SIZE`. Check both themes at and around
  drawing thresholds with focus and playhead. At the narrowest step a rest must be visible and less prominent than a ghost stroke.
- **Input.** Use `step()` and `fake::advance` for frame and idle timing. Check the first effect before `harness.run()` settles.
  Mix fresh and queued events. Replay clicks from before and during a drag, dialog or write.
  Type the first digit on mouse release. Commit the last character as a button appears. Test raw pointer and reader targets.
  Replace a sound between press and release. Try both panels of a shared instrument and a late knob turn.
- **Test the gaps between events.** Act while a command waits and again after acceptance but
  before the first buffer. With an action pending, compare the original queue recovering with
  immediate and delayed replacement. Hold keys across both. Check which commands arrive, in
  what order and how often. A refused export keeps the file. Change clocks, grids and cell lengths.
  Try two edits and Undo before one buffer. Rejoin on a beat rounded up to its first frame. Compare strokes,
  row and overview playheads and redraw on both sides of output delay, including several onsets on one sample.
- Compare playback and WAV timing, warnings and tails for muted, missing, restored
  and repeated hits at several tempos. Check all strengths at ordinary and high rates.
- **Break each new, changed or moved rule in a copy.** Alter one condition, argument or call at a time and
  restore it. Record the failing assertion. A build error or zero tests tell us nothing about runtime
  behaviour. If no test notices, strengthen one, explain equivalence or report the gap, even at 100% coverage.
- If a line is unreachable, look for duplicate checks before making an exception.

## Done means

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items --locked
RUSTDOCFLAGS="-D warnings" cargo doc -p syzygy --bin syzygy --no-deps --document-private-items --locked
cargo test --workspace --locked --no-fail-fast
```

Run [coverage](COVERAGE.md#command) and check Mac test targets as in CI. Linux CI rejects
items used only on Mac. Before pushing from a Mac, also run Clippy and tests in a copy
with `target_os = "macos"` replaced by `target_os = "none"` to find them.

Try visible changes in a real window with `HOME` set to an empty temporary folder.
With `UPDATE_SNAPSHOTS` unset, run `cargo test -p syzygy --bin syzygy --locked -- --ignored snapshot`.
Inspect differences before changing the references.

[Report](TESTING.md#passing-work-to-another-reviewer) revision, checks, failures, risks and gaps.
Separate native tests, cross-builds and virtual audio. Only a person can judge sound. Say when nobody listened.

Make one compiling local commit per concern, e.g. `fix(app): …`. Push, open or merge a PR,
tag or release only when the maintainer asks. No retries, polling or scheduled jobs unasked.

## Before a review

Check the full diff again after fixes. Name each changed rule's owner, observable effect
and test or lint. Run strict Clippy on production code. Report gaps and partial checks.

- **Promises.** Look for "cannot", "never", "always" and "only" in code, commits, descriptions and this guide.
  Try the smallest fix before weakening a promise.
- **Completeness.** In a copy, add a variant to an enum with a complete list. Try constants and special meanings
  of `None` too. Check states, loops, generators and text symbols. Test promised order independently.
  Only when changing `all_variants!`, test omissions and repeats with matching lengths. Pair each
  `compile_fail` with a passing twin. Stable rustdoc ignores error codes.
- **Validation.** In a disposable copy, tighten only the reader's limit. Save and reopen a pattern and a session
  at the limit. Just over it, check the exact error and unchanged bytes of both files.
- **Model.** When changing a model or its data flow, add a field in a copy. Trace it through edits, saves and
  playback. Test public APIs for empty input, repeats and recovery. Document caller obligations.
- **Callers.** Trace changed APIs, modes and helpers across the workspace. Separate production paths including
  Mac-only code from examples and tests. Check public contracts before removing test-only paths. After moving
  tests or changing generators, check filters and compare inputs replayed by `proptest-regressions`.
- **Cost.** Measure first use, unchanged updates, repeated edits and retries. Match profile, sample rate and workload.
  Exclude setup. Verify results on the production path. Test stable counts. Benchmark before and after, giving thread,
  repetitions and units. Separate cumulative allocations, peak memory, CPU time, GPU time and audio latency.

## Reviews

Review each feature, fix and refactor. Repeat when fixes change the design. Give a fresh agent on the
strongest model the goal and code without the author's verdict. It works in a copy and changes, posts
and starts nothing in the project itself. One relevant view suffices for a small change.
- Split large changes. Give a model or other groundwork its own PR when it can stand alone. Review the model
  before building on it, storage and performance as soon as testable, then the full diff and user journeys.
- Include Tests from the first review of a large change or move. Include Performance from the first
  review for new or moved work per frame, edit, buffer or retry.

| View | Asks |
|---|---|
| Drummer without software experience | Give only the musical goal. Can I do it without being told? What do the words mean? |
| QA engineer | Keys, screen reader, smallest window, Undo, crash, full disk, two windows |
| Senior Rust developer | Errors, ownership, threads, invalid states, tests that prove nothing |
| Performance | What gets built, copied, read or drawn on each edit or retry? Which measurement justifies it? |
| Long-term maintainer | What does one more of each kind cost? Which boundaries and duplicated rules justify action now? |
| Tests | Break each rule, one at a time, old ones that moved too. Which does no test notice? |

**Findings.** Give the location, user impact, evidence from a test or the code, and the smallest fix. If
there is no issue, say so and never invent one. For design, trace two likely additions, count the places to
change and identify those the compiler misses. Give the cost, size, risk and timing of any recommendation.

**Follow-up.** Verify every finding in code and account for it in the plan.
- For defects in the change or recurring bugs, start with a failing test. Fix the underlying cause now.
- If a realistic trial silently loses meaning or a public API allows inconsistent state, recommend the smallest
  safeguard now. Distinguish that risk from a shipped bug and from the trial feature.
- Recommend action on the rest. To defer, give a technical reason (never effort alone) and a test for revisiting it.

**Learn from misses.** If a review could have caught a finding, strengthen the check or ask about that class of mistake.
Compare guide edits rule by rule, check links and examples and keep this file within 200 lines.

**Keep these choices unless there is new evidence.**

- The model is compared instead of sending events, although that looks indirect.
- The wide `AudioOutput` trait makes the compiler flag affected callers.
- `sequencer.rs` and `maker.rs` are large but each does one job.
- Playback and WAV share one mixer. The screen and SVG share one overview layout.
