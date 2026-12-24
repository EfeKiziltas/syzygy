# Test coverage

Production code is held at 100% line and 100% function coverage. Region
coverage is reported but not enforced.

## Command

```sh
cargo llvm-cov --workspace --all-targets \
  --ignore-filename-regex '(benches/|examples/|crates/app/src/main\.rs|crates/app/src/dialogs\.rs|crates/app/src/native_menu\.rs|crates/app/src/app/hardware_tests\.rs|crates/audio/src/device\.rs)' \
  --summary-only --fail-under-lines 100 --fail-under-functions 100
```

Needs `cargo install cargo-llvm-cov` and `rustup component add llvm-tools-preview`.
Tests marked `#[ignore]` (real audio device, GPU snapshots) are not run and not counted.

## What is not measured

Whole files only, each one a thin layer over something that needs a real device or window.

| File | Lines | Why |
| --- | --- | --- |
| `crates/app/src/main.rs` | 261 | Sizes and starts the native window with eframe and forwards `AudioOutput` calls to the real `Player`. |
| `crates/app/src/dialogs.rs` | 31 | Only `rfd` native file dialog calls; the app asks through the `Host` trait, which tests fake. |
| `crates/app/src/native_menu.rs` | 135 | Only `muda` calls that build the macOS menu bar and turn a click into a `MenuAction`; it needs a real macOS application. The actions and what they do live in `menu.rs` and `app.rs` and are tested. |
| `crates/audio/src/device.rs` | 95 | Only `cpal` calls that open the real output stream; everything it hands over lives in `player.rs` and is tested. |
| `crates/app/src/app/hardware_tests.rs` | 347 | Test code that needs a real audio device or a GPU, so every test in it is `#[ignore]`. |
| `benches/`, `examples/` | n/a | Not production code. |
