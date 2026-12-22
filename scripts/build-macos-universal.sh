#!/usr/bin/env bash
# Builds the binary of a release: target/release/syzygy, one file that runs on
# Apple silicon and on Intel. The release workflow runs this, and so does
# whoever makes a release by hand. scripts/bundle-macos.sh makes the app of it.
#
# Usage: scripts/build-macos-universal.sh
# Both targets have to be installed:
#   rustup target add aarch64-apple-darwin x86_64-apple-darwin
#
# A Rust program carries the paths of the source files it was built from, for
# its panic messages. Those of the dependencies and of the standard library
# lie in the home folder of whoever builds, so they hold that account's name.
# Here they are written as /cargo, /rustup and /syzygy instead, and the build
# fails if the home folder is still named in the binary: a release built on
# somebody's own Mac must not publish where it was built.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

cargo_home="${CARGO_HOME:-$HOME/.cargo}"
rustup_home="${RUSTUP_HOME:-$HOME/.rustup}"

# Cargo takes the flags from this variable apart at this character, so a
# folder with a space in its name does no harm. It replaces RUSTFLAGS.
separator=$'\x1f'
flags="--remap-path-prefix=$cargo_home=/cargo"
flags+="$separator--remap-path-prefix=$rustup_home=/rustup"
flags+="$separator--remap-path-prefix=$root=/syzygy"
export CARGO_ENCODED_RUSTFLAGS="$flags"

cargo build --release --locked --target aarch64-apple-darwin
cargo build --release --locked --target x86_64-apple-darwin

mkdir -p target/release
lipo -create -output target/release/syzygy \
  target/aarch64-apple-darwin/release/syzygy \
  target/x86_64-apple-darwin/release/syzygy

# Counted with awk, which ends well whether it finds a line or not: if the
# binary cannot be read, `strings` fails, and so does the build.
named="$(strings -a target/release/syzygy |
  LC_ALL=C awk 'index($0, ENVIRON["HOME"] "/") { n++ } END { print n+0 }')"
if [[ "$named" != "0" ]]; then
  echo "error: target/release/syzygy names the home folder $named times" >&2
  exit 1
fi
echo "Built $root/target/release/syzygy ($(lipo -archs target/release/syzygy))"
