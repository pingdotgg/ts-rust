#!/usr/bin/env bash
# The linker of the optimized Linux build: build-release.sh gives it to rustc (-Clinker). rustc passes the crates as LLVM
# bitcode and does no LTO, so the one LTO pass is lld's. That gives two things that rustc has no option for:
#   - context sensitive PGO: a link with counters that are added after the inliner, a second training, and the real link
#     with both profiles. Each inlined copy of a function then has the counts of its own caller.
#   - the object file of the LTO, so that compact-eh.py can shrink the unwind tables before the final link.
# env (build-release.sh): RELEASE_WORK, RELEASE_LLVM (dir of the LLVM tools), RELEASE_LTO and RELEASE_COUNT (linker arguments
#   of the LTO and of the counters, one per line), RELEASE_TRAIN (dir of the training projects), CC, LLVM_PROFDATA, and
#   RELEASE_CS_PROFILE (the profile: an existing one is used, else this script trains and writes it)
set -euo pipefail
here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
work=$RELEASE_WORK profile=$RELEASE_CS_PROFILE
mapfile -t lto <<< "$RELEASE_LTO"
mapfile -t count <<< "$RELEASE_COUNT"
args=("$@")
for i in "${!args[@]}"; do [[ ${args[i]} != -o ]] || out=${args[i + 1]}; done
# link <output> <more arguments>...
link() {
  local i o=$1
  shift
  for i in "${!args[@]}"; do [[ ${args[i]} != -o ]] || args[i + 1]=$o; done
  "$CC" "${args[@]}" "$@"
}

if [[ ! -f $profile ]]; then
  link "$work/tsgo-cs" "${lto[@]}" "${count[@]}"
  "$here/../../../scripts/goport/pgo-train.sh" profile "$RELEASE_TRAIN" "$work/tsgo-cs" "$profile"
fi

rm -f "$work"/lto.o*
link "$out" "${lto[@]}" "-Wl,--lto-cs-profile-file=$profile" "-Wl,--lto-obj-path=$work/lto.o"
mapfile -t objects < <(printf '%s\n' "$work"/lto.o* | sort -V)
"$here/compact-eh.py" "$RELEASE_LLVM/llvm-objdump" "${objects[@]}"
# These objects take the place of the bitcode. They come before the crates and define all that the crates had, so lld opens no
# bitcode crate again.
new=()
for arg in "${args[@]}"; do
  if [[ $arg == *.rcgu.o ]]; then
    new+=("${objects[@]}")
    objects=()
  else
    new+=("$arg")
  fi
done
args=("${new[@]}")
link "$out"
