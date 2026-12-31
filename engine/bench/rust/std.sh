#!/bin/bash
# Writes src/rust/{core,alloc,std}.txt from the sources that come with Rust (`rust-src`).
# usage: std.sh <codescope> <scratch folder>
# Most methods of numbers are written by macros, so core and alloc are expanded first.
set -e
bin=$(realpath "$1"); mkdir -p "$2"; cd "$2"
lib=$(rustc --print sysroot)/lib/rustlib/src/rust/library
to=$(dirname "$0"); to=$(cd "$OLDPWD" && cd "$to/../../src/rust" && pwd)
for c in core alloc; do
  RUSTC_BOOTSTRAP=1 rustc --edition 2024 --crate-type lib --crate-name $c "$lib/$c/src/lib.rs" -Zunpretty=expanded --cap-lints allow -o $c.rs
done
"$bin" debug core.rs --outline core_arch arch core_simd simd intrinsics rt unicode bench contracts field va_list ub_checks num_buffer imp niche_types > "$to/core.txt"
"$bin" debug alloc.rs --outline intrinsics testing > "$to/alloc.txt"
"$bin" debug "$lib/std/src/lib.rs" --outline sys sys_common backtrace_rs core_arch arch keyword_docs simd rt test_helpers solid illumos solaris hermit \
  horizon espidf fuchsia haiku hurd l4re nto redox vita vxworks wasi wasip2 uefi trusty xous cygwin aix netbsd openbsd dragonfly freebsd nuttx qurt rtems \
  lynxos motor > "$to/std.txt"
wc "$to"/{core,alloc,std}.txt
