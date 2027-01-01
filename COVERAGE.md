# Test coverage

Production code is held at 100% line and 100% function coverage. Region
coverage is reported but not enforced.

## Command

```sh
exclude='(benches/|examples/|crates/app/src/main\.rs|crates/app/src/dialogs\.rs|crates/app/src/(apple_menu|native_menu)\.rs|crates/app/src/app/hardware_tests\.rs|crates/player/src/device\.rs)'
cargo llvm-cov --workspace --all-targets --locked \
  --ignore-filename-regex "$exclude" \
  --summary-only --fail-under-lines 100 --fail-under-functions 100
```

Needs `cargo install cargo-llvm-cov` and `rustup component add llvm-tools-preview`.
Tests marked `#[ignore]` (real audio device, GPU snapshots) are not run and not counted.

## When LLVM reports “functions have mismatched data”

LLVM can skip a coverage record when its hash differs from the profile.
Check every affected function before trusting a 100% report. Keep the
warnings, exclusions and thresholds unchanged.

### Identify the records

Keep the binaries and profiles from the same run. In the same shell as
[the coverage command](#command), repeat just the report. Use one LLVM
worker because parallel dumps can hang or crash.

```sh
work=$(mktemp -d)
LLVM_COV_FLAGS='-j=1 --dump' cargo llvm-cov report -v \
  --ignore-filename-regex "$exclude" >"$work/report" 2>"$work/log"
grep 'hash-mismatch:' "$work/log" | sort | uniq -c
```

Group by symbol and hash. Several binaries can carry the same unused
Rust function with hash `0x0`. A zero hash alone proves nothing. If the
builds may be mixed, repeat the coverage command with a fresh
`CARGO_TARGET_DIR` and keep that directory for the investigation.

### Verify the execution counts

Set `profile` to the path after `-instr-profile=` in `$work/log`, `exe` to a test
binary from the original Cargo `Running` lines and `file` to the source
path. Replace `low_db` with a distinctive part of the symbol. Run each
relevant test binary separately with a fresh profile.

```sh
tools="$(rustc --print target-libdir)/../bin"
"$tools/llvm-profdata" show --counts --function=low_db "$profile"
trial=$(mktemp -d)
LLVM_PROFILE_FILE="$trial/%p.profraw" "$exe"
"$tools/llvm-profdata" merge -sparse "$trial"/*.profraw -o "$trial/test.profdata"
"$tools/llvm-cov" show -j=1 "$exe" -instr-profile="$trial/test.profdata" "$file"
```

For combined line counts, copy the `llvm-cov report` command from
`$work/log`. Change `report` to `show`, drop `--dump` and append
`--sources "$file"`. Keep every `-object` and the original profile.
Check the function body for hits in both the isolated and combined reports.

### Check that missing execution would fail the gate

Work on a **copy** of the counts.

```sh
"$tools/llvm-profdata" merge -text "$profile" -o "$work/counts.txt"
"$tools/llvm-profdata" merge -sparse "$work/counts.txt" -o "$work/check.profdata"
```

Repeat the original `llvm-cov report` command with only the profile path
changed to `$work/check.profdata`. First confirm the same totals. Then
remove every complete record for the function from `$work/counts.txt`.
Repeat only the second merge and report again. The function and its
lines should now be uncovered. Investigate any unexplained mismatch,
especially a nonzero hash, before accepting the result.

### Functions with several symbols

Search for the name **anywhere in the symbol**. Rust can append the calling
crate's name. A suffix search for `low_db` can miss calls from the document
crate, leaving the getter covered after you remove the audio records.

For [`EqSettings::low_db`](crates/audio/src/eq.rs), add the hits from the
audio, golden and document test binaries. Include any other callers.
Compare the sum with the combined report. Removing every record in a copy
should uncover the getter and its three lines. For multiple affected
functions, repeat individually and together. Count distinct functions and
lines, regardless of how many binaries emit warnings.

## What is not measured

Whole files only, each one a thin layer over something that needs a real device or window.

| File | Why |
| --- | --- |
| `crates/app/src/main.rs` | Sizes and starts the native window with eframe and forwards `AudioOutput` calls to the real `Player`. |
| `crates/app/src/dialogs.rs` | Only `rfd` native file dialog calls; the app asks through the `Host` trait, which tests fake. |
| `crates/app/src/apple_menu.rs` | Installs the shared macOS menu bar, forwards Quit to the window and releases the native event handler. It needs a running Mac application. |
| `crates/app/src/native_menu.rs` | Only `muda` calls that build the macOS menu bar and turn a click into a `MenuAction`; it needs a real macOS application. The actions and what they do live in `menu.rs` and `app.rs` and are tested. |
| `crates/player/src/device.rs` | Only `cpal` calls that open the real output stream; everything it hands over lives in `player.rs` and is tested. |
| `crates/app/src/app/hardware_tests.rs` | Test code that needs a real audio device or a GPU, so every test in it is `#[ignore]`. |
| `benches/`, `examples/` | Not production code. |
