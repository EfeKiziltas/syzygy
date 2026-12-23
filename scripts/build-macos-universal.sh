#!/usr/bin/env bash
# Builds the binary of a release: target/release/syzygy, one file that runs on
# Apple silicon and on Intel. The release workflow runs this, and so does
# whoever makes a release by hand. scripts/bundle-macos.sh makes the app of it.
#
# Usage: scripts/build-macos-universal.sh
# Both targets have to be installed:
#   rustup target add aarch64-apple-darwin x86_64-apple-darwin
#
# It runs on a Mac, with Apple's tools, and on Linux, where the release
# workflow runs it. Linux needs clang, lld and the LLVM tools in one folder,
# named by LLVM_BIN (/usr/lib/llvm-18/bin if it is not set), and SDKROOT set to
# a macOS SDK. Apple's licence keeps its SDK on Apple's computers, so there it
# is the OSXCross Open SDK, which lists what macOS offers without holding any
# file of Apple's. Syzygy has no C code, so the SDK is used for linking only.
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

case "$(uname -s)" in
  Darwin)
    llvm=""
    lipo=lipo
    otool=otool
    strings=strings
    ;;
  Linux)
    llvm="${LLVM_BIN:-/usr/lib/llvm-18/bin}"
    lipo="$llvm/llvm-lipo"
    otool="$llvm/llvm-otool"
    strings="$llvm/llvm-strings"
    for tool in clang ld64.lld llvm-lipo llvm-otool llvm-strings; do
      if [[ ! -x "$llvm/$tool" ]]; then
        echo "error: $llvm/$tool is missing (install clang, lld and llvm, or set LLVM_BIN)" >&2
        exit 1
      fi
    done
    if [[ ! -d "${SDKROOT:-}/System/Library/Frameworks" ]]; then
      echo "error: SDKROOT has to name a macOS SDK, it is '${SDKROOT:-}'" >&2
      exit 1
    fi
    ;;
  *)
    echo "error: a Mac program is built on macOS or on Linux, not on $(uname -s)" >&2
    exit 1
    ;;
esac

cargo_home="${CARGO_HOME:-$HOME/.cargo}"
rustup_home="${RUSTUP_HOME:-$HOME/.rustup}"

# Cargo takes the flags from this variable apart at this character, so a
# folder with a space in its name does no harm. It replaces RUSTFLAGS.
separator=$'\x1f'
remap="--remap-path-prefix=$cargo_home=/cargo"
remap+="$separator--remap-path-prefix=$rustup_home=/rustup"
remap+="$separator--remap-path-prefix=$root=/syzygy"

# Builds one half: the Rust target, then the name clang has for its processor.
# On a Mac the system's linker is found without help. On Linux clang is the
# linker, told which Mac to link for and to use lld.
build() {
  local flags="$remap"
  if [[ -n "$llvm" ]]; then
    flags+="$separator-Clinker=$llvm/clang"
    flags+="$separator-Clink-arg=--target=$2-apple-macosx"
    flags+="$separator-Clink-arg=-fuse-ld=lld"
  fi
  CARGO_ENCODED_RUSTFLAGS="$flags" cargo build --release --locked --target "$1"
}
build aarch64-apple-darwin arm64
build x86_64-apple-darwin x86_64

# A Mac program names the libraries it loads as it starts, and where it found
# them is up to the SDK it was linked with. Linux cannot start the program to
# see, so the list of each half is read, from the file of that half alone:
# of a file with two halves, otool lists both on one machine and one on
# another. Each half has to load libSystem, as every Mac program does, and
# nothing that is not part of macOS. A line with a library begins with a tab.
for half in aarch64-apple-darwin x86_64-apple-darwin; do
  loads="$("$otool" -L "target/$half/release/syzygy" | LC_ALL=C awk '
    !/^\t/ { next }
    $1 == "/usr/lib/libSystem.B.dylib" { based = 1 }
    $1 !~ "^(/System/Library/Frameworks/|/usr/lib/)" { foreign = foreign " " $1 }
    END { print (based ? "" : " no-libSystem") foreign }')"
  if [[ -n "$loads" ]]; then
    echo "error: target/$half/release/syzygy loads:$loads" >&2
    exit 1
  fi
done

mkdir -p target/release
"$lipo" -create -output target/release/syzygy \
  target/aarch64-apple-darwin/release/syzygy \
  target/x86_64-apple-darwin/release/syzygy

# Counted with awk, which ends well whether it finds a line or not: if the
# binary cannot be read, `strings` fails, and so does the build.
named="$("$strings" -a target/release/syzygy |
  LC_ALL=C awk 'index($0, ENVIRON["HOME"] "/") { n++ } END { print n+0 }')"
if [[ "$named" != "0" ]]; then
  echo "error: target/release/syzygy names the home folder $named times" >&2
  exit 1
fi

# lipo can end well and leave a half out, so each is asked for by name, one
# name a call: given two, the lipo of some Macs takes the second for a file.
# The list is read into a variable before it is printed: a command that fails
# inside the text of an `echo` does not stop the script.
for arch in arm64 x86_64; do
  if ! "$lipo" target/release/syzygy -verify_arch "$arch"; then
    echo "error: target/release/syzygy has no $arch half" >&2
    exit 1
  fi
done
archs="$("$lipo" -archs target/release/syzygy)"
echo "Built $root/target/release/syzygy ($archs)"
