# Working on Syzygy

A drum machine for practising polymetry and polyrhythm: Rust, egui, macOS first.
This file is how to change the code and how to review it. Read next, as needed:

- [README.md](README.md): what the app does, its architecture, how to release.
- [CONTRIBUTING.md](CONTRIBUTING.md): sounds, instruments, settings and file versions.
- [COVERAGE.md](COVERAGE.md): the coverage command and what it leaves out.

Its users are drummers, not programmers. Judge what they see and read by that:
the shortest way to the result, plain words, British spelling.

## Before every change

Ask these again at each step, not only at the end:

1. **Whose job is it?** One type owns a rule and the state it is about.
   `RecoveryCopy` alone knows when a copy is due, failing or in the way; the app
   asks it. If two fields have to be kept in step by hand, they want a type.
2. **Is it already said somewhere?** The `knobs` list of a design is the only
   place with a knob's name and range; sliders and files both go by it.
3. **What happens when somebody adds one more?** Prefer a design in which the
   compiler lists the places to change.
4. **Which way does it depend?** engine ← audio ← export ← document ← app, never
   back. Beside them, audio ← player ← app: only the player knows the sound card.
   The engine knows nothing of sound and the document nothing of the window. A
   crate that needs a new dependency for a change may be the wrong place for it.
   The clock, the file dialogs and the sound output are behind the `Host` and
   `AudioOutput` traits, which tests fake.
5. **Is it simpler afterwards?** No abstraction for a case that does not exist.
   A large file with one job is fine; a small one with three is not.
6. **What runs again?** Follow a slider drag, a frame with no change and a full
   queue. Which inputs changed, and which work does that actually justify?

Fix the cause, in the place that owns it. When the same kind of bug comes a second
time, the structure is the bug: say so and propose the smallest change to it.

## Rust, as it is done here

**No panics**, in tests either: no `unwrap`, `expect`, `panic!` or `list[i]`.
Return a typed error (`thiserror`), use `get`, or make the case impossible. Tests
return `Result<(), Box<dyn Error>>` and use `?` and `ok_or("what is missing")`.

**Make a forgotten field a compile error.** Take a struct apart by name wherever
all of it matters, and never end the pattern with `..`:

```rust
// storage.rs: a new track setting does not compile until it is written or left out.
let TrackRow { id: _, instrument, cell, step, /* … every field … */ solo } = row;
```

**Name things by what they are, not where they are.** A place changes as soon as a
row is moved or removed:

```rust
LoadSound(usize)  // wrong: another track may be there when this is answered
LoadSound(RowId)  // right: `Model::place_of` finds it, or it is gone
```

**Let the type hold the rule.** `Tempo::new` refuses what is out of range, so nobody
who has a `Tempo` checks it again. Prefer an enum to two flags, and an enum to a
`bool` once a third case is near.

**Musical time is exact.** Beats and steps are fractions (`Beats`, `StepDuration`).
Floats are for drawing and for sample positions, at the very end.

**The audio callback never allocates, frees, locks, logs, panics or touches a file.**
What it is done with goes back through the `retired` queue and is freed elsewhere. A
test counts what is allocated, and the `clippy.toml` of `audio`, `player` and `engine`
forbids by name what waits, logs or opens a file. A new command needs its place in that test.

**Compare, do not notify.** The app compares the model with what it was. Undo, the
title, the audio thread and the recovery copy all follow from that, so no edit has
to tell anybody. `ui.rs` says which of the three ways a change takes. What is compared
is one value, compared whole (`Tracks`), and the result is made from that value alone.

**Lints are not silenced** to get on. If one is wrong, use `#[expect(…)]` on the
smallest item, with a `reason` unless the line above it already says why.

**Comments say what is and why**, never what was or what was changed; that is for the
commit. No comment for what the code already says.

### Repeated work

Follow a change from the control to the output, including preparation on the
window thread. A setting can change what must be sent without changing what
must be made. For example, volume and count-in change the metronome command.
Only the click sound and sample rate determine the two sample buffers.

- Measure first use, an unchanged update, a series of small edits and a retry
  separately. Count expensive calls, allocations or bytes inside the operation.
  Set up the test and reserve room in the fake output's log before measuring.
- Remove unnecessary work first. If sharing a result helps, bound what stays in
  memory and name the inputs that make it stale. Change each input separately.
  Check both that a new result is correct and that unrelated edits reuse it.
- Test the cost alongside the result. A send that allocates nothing because it
  silently drops a change is a bug. Check what the output received. Prefer a
  stable count in a regression test and time the operation in a benchmark.

### Audio commands

Distinguish a request waiting for room, a command the queue accepted and a
change the audio thread has reported. The output can still say Stopped after
Play was accepted. If the queue is full, retry only while the command is still
wanted. Never resend an accepted Play. Stop takes priority over pending edits.
Prepared samples can survive a refusal even though the settings are still due.

For each pending action, ask what survives a change of output. Send the current
pattern and settings to the replacement. It starts silent. Discard old Play
requests and one-off previews wherever they are held, including in the window.

### egui

- It draws every frame. A click is seen while drawing, so what it changes shows one
  frame later: ask for a repaint.
- Only the last scroll request of a frame counts. The list decides once per frame, in
  `focus::scroll_list`; what a card or a handle wants shown, it returns.
- A control that goes away when it is pressed passes the keyboard on (`focus::pass_to`).
- Name widgets by `RowId`, never by place, or focus and text move to another track.
- Everything works with the mouse, with the keys and with a screen reader. The three
  do not take the same path: `by_key` is where they part, so try each, and all of them
  again after a fix to one. A number is also dragged and typed.

## Tests

- **Start with a test that fails** for the reason you expect. A test that passes
  before the fix has not found the bug: check its window size, its timing, its data.
- **Assert what a user or caller gets.** Establish the starting state and
  derive the expected result independently of the code under test.
- **Use the app's real sizes**, `OPENING_SIZE` and `MIN_SIZE`, for anything that is
  scrolled to. In a window of any other size a bug can hide. So it can when the list
  jumps, as it does in a test: have it `glide`, as in the app.
- `harness.run()` goes on until the window rests. Use `step()` for what happens in the
  very next frame, and move the clock with `fake::advance`. Each event gets a frame of
  its own there: what has to happen within one, do to the app itself.
- **Test the gaps between events.** Change a sound while Play waits and again
  after acceptance but before the first buffer. Check the order and number of
  commands through the count-in. Expect no automatic preview in either case.
  Check that previews work again after Stop and that Listen still works during
  playback.
- Refuse a preview, then try the same output, an immediate replacement and one
  that returns later. Keep the preview pending through the disconnected frame
  so that the test can catch a missing cancellation on replacement.
- **Break it on purpose.** Each condition, each value that is handed on, each line that
  could be left out: change them one at a time in a copy of the project; a test must
  fail. This goes for all code that is new, changed *or moved*, not only for the fix.
  100% coverage says that a line ran, not that anybody checks what it does.
- **Only one thing may be wrong in the data of a test.** Else it passes for another
  reason: a link to a broken file is refused, whether links are looked at or not.
- A line that no test can reach often means that two checks are one. Join them before
  thinking of an exception.
- Tests touch no real file, device or folder of the user. They use `tempfile` and the
  fakes.

## Done means

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items --locked
cargo test --workspace --locked --no-fail-fast
```

and the coverage command in COVERAGE.md. CI is Linux: code that only a Mac compiles
hides unused code from a check on a Mac. So before a push, also run clippy and the
tests on a copy in which `target_os = "macos"` is replaced by `target_os = "none"`.

What the user sees is also tried in the real window. Start the app with another home
folder, `HOME=<empty folder> <binary>`, so that nobody's patterns are touched. Nobody
but a person can judge a sound: say that it was not listened to.

Report what was checked, what failed and what was not tried. One commit for each
concern, as `fix(app): …`, `feat(audio): …` or `refactor(engine): …`, each of which
compiles. Commit locally; push, open or merge a pull request, tag and release only
when the maintainer says so. No retries, polling or scheduled jobs unasked.

## Before a review

A review is for what the author cannot see. These the author can, and does first. The
code of a fix is as new as any other: it goes through this list again.

1. **Try to make each promise untrue.** Look for "cannot", "never", "always" and "only"
   in the comments, the commits, the description *and in this file*. "No setting can be
   left out of the comparison" takes one throwaway setting to test. A rule that nothing
   guards is a wish: give it a test or a lint, or say that it has none.
2. **Exercise the whole task.** If another program is to export a pattern, write
   that program as a test, and let it export all three kinds of file, not two.
   For a repeated action, report the workload and cost per action. Compare
   before and after a change, or first and subsequent uses of a new feature.
   Say what the measurement leaves out.
3. **Use what is public as a stranger would.** With an empty pattern, twice, with a plain
   `File`, after an error. What must be known for that is in its documentation.
4. **After a move, look for what went by the old place** and says nothing when it finds
   nothing: a `cargo test -p …` in a comment that runs 0 tests, a file in
   `proptest-regressions`, a `pub` that only its own crate still needs.
5. **Break every rule** of the code that is new, changed or moved, as under Tests.

## Reviews

A review follows every feature, every fix and every refactor, and again after the
findings are fixed if the fixes changed the design. A small change needs a small review:
one view, and only what it touches. A large one, or a move, gets the Tests view already
in the first review. Include the Performance view from the first review of
work that repeats per frame, edit, buffer or retry.

**Who.** A fresh agent on the strongest model, which gets the code and the goal, not
the author's opinion of it. It works in a copy and changes, posts and starts nothing
of the project itself. Pick the views that the change needs:

| View | Asks |
|---|---|
| Drummer without software experience | Can I do it without being told? What do the words mean? |
| QA engineer | Keys, screen reader, smallest window, Undo, crash, full disk, two windows |
| Senior Rust developer | Errors, ownership, threads, invalid states, tests that prove nothing |
| Performance | What gets built, copied, read or drawn on each edit or retry? Which measurement justifies it? |
| Maintainer in five years | Borders, duplicated rules, what one more of each kind costs |
| Tests | Break each rule, one at a time, old ones that moved too. Which does no test notice? |

**What a finding needs.** The place, what somebody meets, how it was shown ("proved by
a test" or "follows from the code"), and the smallest fix. A finding on design also
names what it costs today or for a likely change, its size, its risk, and whether to
do it now, later or never. If a part has no problems, the reviewer says so and does not
invent a finding.

**Trace a change.** For design, follow two likely additions through the code, such as
a new setting of a track or a new export. Count the places, and name those that the
compiler does not.

**What the author does with it.** Check every finding against the code first; reviewers
are wrong too. A flaw in the change itself is fixed at once, with a failing test
first. Anything else is reported with a recommendation. "Later" needs a reason that
is about the code, such as a feature that will change it anyway, and never only that it is
work. If a bug has already come from it, it is not for later.

**What is learnt from it.** Ask of each finding whether it was already there at the review
before. If so, a question was missing: put it into this file, for the kind of problem
and not for the one case, and in place of a weaker one where there is one.

**Looks odd, but is right.** Do not "fix" these without a new reason:

- Comparing the model instead of sending events, although it looks indirect.
- `AudioOutput` is a wide trait: the compiler drives every change to it.
- `sequencer.rs` and `maker.rs` are large, but each does one thing.
- Playback and the WAV export share one mixer, so that they sound the same.
- One layout for the overview on the screen and the one in the SVG file.
