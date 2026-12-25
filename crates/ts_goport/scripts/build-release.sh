#!/usr/bin/env bash
# Builds the shipped tsc (bin/tsgo.rs, cargo feature noembed) of one target, optimized with a profile of real runs (PGO).
# release.yml, bench-apps.yml and `scripts/goport/testbox.sh release-build` use it, so a timed tsc is built as the shipped one.
#
# usage: build-release.sh <out-dir> [<target>]
#   target  default: the host; on Linux <cpu>-unknown-linux-musl, static and at a fixed address, so it starts on any Linux;
#           on Windows <cpu>-pc-windows-gnullvm. With RELEASE_PROFILES a Linux host can build a Windows target too, but not with
#           the profiles of a Windows host: cargo hashes the path of a crate with its separator, so the symbol names differ.
# Writes <out-dir>/bin/tsgo (stripped, with the lib files next to it), bin/BUILD.txt, tsgo.unstripped, the profiles
# (ir.profdata, tiers.csv; Linux: cs.profdata) and the build logs.
#
# Steps:
#   1. An instrumented build. The standard library is built from source too, so it gets the profile and the flags.
#   2. Training: scripts/goport/pgo-train.sh runs what users run on 8 projects, and makes ir.profdata and the tiers.
#   3. The optimized build. The functions that take 99.9% of the counts are compiled for speed, all others for size.
#      Linux: rustc does not do the LTO, lld does. pgo-link.sh is the linker: it counts and trains once more after the
#      inliner (cs.profdata), makes the unwind tables smaller, and links. macOS and Windows: rustc does the LTO.
#
# On Linux, two builds of one commit with the same cc (it compiles memfast.c and calls the linker) give the same bytes: also on
# another machine, at another path and for another user. Not on an emulated CPU, it is too slow (pgo-train.sh, profile).
# On macOS and Windows only with the same profiles (RELEASE_PROFILES).
#
# env: RELEASE_TRAIN     dir of the training projects (default /tmp/tsc-train). pgo-train.sh setup fills it: git and npm.
#      RELEASE_PROFILES  an <out-dir> of the same commit and target: take its profiles, no training
#      RELEASE_CARGO     default scripts/run-cargo-capped.sh; the workflows set cargo
#      RELEASE_VERSION   the version that the tsc reports (default: the TypeScript version of the source)
#      CC                Linux: the C compiler of the target, which also links (default cc)
# Needs rustup, git, npm and python3; on Linux also cc and sudo with no password (pgo-train.sh profile).
#
# Trap: a cargo feature, profile setting or std feature that only one of the builds has changes the symbol names. Then no
# function finds its counts, and the tsc is slow and big. The check after step 3 looks for this.
set -euo pipefail
case "${1:-}" in "" | help | -h | --help) sed -n '2,/^set -euo/p' "$0" | sed -e '$d' -e 's/^# \{0,1\}//'; exit 2 ;; esac

export RUSTUP_TOOLCHAIN="${RUSTUP_TOOLCHAIN:-1.95.0}"
export RUSTC_BOOTSTRAP=1 CARGO_INCREMENTAL=0 # -Zbuild-std on the stable toolchain
[[ -z ${RELEASE_VERSION:-} ]] || export GOPORT_BUILD_VERSION=$RELEASE_VERSION
here="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd -- "$here/../../.." && pwd)"
os=$(uname -s) tool="" exe="" # the ends of the names of a host program and of the tsc
case $os in MINGW* | MSYS* | CYGWIN*) os=Windows tool=.exe ;; esac
# path <dir>: the absolute path, C:/... on Windows
path() { if [[ $os == Windows ]]; then cygpath -m "$(cd -- "$1" && pwd)"; else (cd -- "$1" && pwd); fi; }

host=$(rustc -vV | sed -n 's/^host: //p')
target=${host/%-linux-gnu/-linux-musl}
target=${2:-${target/%-windows-msvc/-windows-gnullvm}}
[[ $target != *-windows-* ]] || exe=.exe
rustup -q toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal --component llvm-tools,rust-src --target "$target" > /dev/null
sysroot=$(path "$(rustc --print sysroot)")
llvm=$sysroot/lib/rustlib/$host/bin
std=$sysroot/lib/rustlib/$target/lib
mkdir -p "$1/bin" "$1/work" "${RELEASE_TRAIN:=/tmp/tsc-train}" "${CARGO_HOME:-$HOME/.cargo}"
out=$(path "$1") work=$(path "$1")/work RELEASE_TRAIN=$(path "$RELEASE_TRAIN")
cd "$repo"

# llvm <option>...: rustc flags that give LLVM these options
llvm() { printf ' -Cllvm-args=-%s' "$@"; }
# link <argument>...: rustc flags for the linker
link() { printf ' -Clink-arg=%s' "$@"; }

# The flags of both builds. LLVM adds the counters before its first inliner pass, so that each function has its own counts.
# The prebuilt compiler_builtins has C parts that a std from source lacks.
flags="$(llvm disable-preinline)$(link "$(echo "$std"/libcompiler_builtins-*.rlib)")"
# A panic that leaves a drop ends the process at once, so no caller of a drop needs code for it (0.4 MB).
flags+=" -Zpanic-in-drop=abort"
flags+=" --remap-path-prefix=$sysroot/lib/rustlib/src/rust=/rust --remap-path-prefix=$(path "${CARGO_HOME:-$HOME/.cargo}")=/cargo"
# The instrumented build. The counters are atomic where the training runs on more than one CPU. The path is in the tsc, so it
# must not change (the training names the file of each run).
gen="-Cprofile-generate=unused -Zno-profiler-runtime$(link "$(echo "$std"/libprofiler_builtins-*.rlib)")$(llvm vp-counters-per-site=8)"
# The optimized build: what is cold (never in 99.9% of the counts), and how much the LTO inliner may grow a hot function.
opt=(profile-summary-cutoff-cold=999000 inline-savings-multiplier=4 inline-savings-profitable-multiplier=2 inline-size-allowance=50
  enable-ext-tsp-block-placement tail-dup-placement-aggressive-threshold=8 disable-select-optimize=false)
use="-Cprofile-use=$out/ir.profdata$(llvm forceattrs-csv-path="$out/tiers.csv" pgo-warn-missing-function)"
last=()
case $target in
  *-linux-musl)
    export CC=${CC:-cc}
    flags+=" -Ctarget-feature=+crt-static -Crelocation-model=static"
    flags+="$(link -fuse-ld=lld "-B$llvm/gcc-ld" -Wl,--icf=all -Wl,-z,keep-text-section-prefix)"
    [[ $target != x86_64-* ]] || flags+=" $("$here/memfast.sh" "$work/memfast.o")"
    wrap=-Wl,--wrap=syscall,--wrap=open,--wrap=read,--wrap=clock_gettime,--wrap=clock_nanosleep,--wrap=fanotify_init,--wrap=raise
    wrap+=,--wrap=sched_yield,--wrap=pthread_create,--wrap=pthread_join,--wrap=recv
    "$CC" -O1 -c "$here/pgo-train-rt.c" -o "$work/pgo-train-rt.o"
    "$CC" -O1 -DCONTEXT_SENSITIVE -c "$here/pgo-train-rt.c" -o "$work/pgo-train-rt-cs.o"
    gen+=" -Clinker=$CC$(link "$work/pgo-train-rt.o" $wrap)"
    # A function that cannot unwind needs no unwind table. (Windows needs one for each function, macOS makes its own form.)
    use+="$(llvm force-remove-attribute=uwtable "${opt[@]:0:4}")"
    last=(-- -Clto=off -Clinker-plugin-lto "-Clinker=$here/pgo-link.sh")
    export RELEASE_WORK=$work RELEASE_TRAIN RELEASE_LLVM=$llvm RELEASE_CS_PROFILE=$out/cs.profdata RELEASE_LTO RELEASE_COUNT
    # Smaller code at no speed cost: one copy of functions that are equal but for constants, a jump table only from 16 cases.
    # apply-ext-tsp-for-size would take 0.25 MB more off, for 0.7% more cycles: only if the tsc gets too big.
    opt+=(enable-merge-functions enable-global-merge-func min-jump-table-entries=16)
    RELEASE_LTO=$(printf '%s\n' "${opt[@]/#/-Wl,-mllvm,-}")
    # No SLP vectorizer: with these counters it takes more than 8 minutes, and it runs after LLVM has added them.
    RELEASE_COUNT=$(printf '%s\n' -Wl,--lto-cs-profile-generate,--lto-cs-profile-file=unused -Wl,-mllvm,-vectorize-slp=false,-mllvm,-vp-counters-per-site=8 \
      -Wl,-u,__llvm_profile_runtime "$std"/libprofiler_builtins-*.rlib "$work/pgo-train-rt-cs.o" $wrap)
    ;;
  *)
    if [[ $target == *-windows-gnullvm ]]; then
      # Not the target windows-msvc: there each cleanup of an unwind is a function of its own, and the tables of an unwind are
      # larger. That is 3.1 MB more on x64. This target has the unwind of Linux (LLVM's libunwind), and calls the C runtime of
      # Windows 10. The toolchain of that host has libunwind and the import libraries (mingw-w64).
      rustup -q toolchain install "$RUSTUP_TOOLCHAIN-$target" --profile minimal --force-non-host > /dev/null
      flags+=" -Clinker=$llvm/rust-lld$tool -Clinker-flavor=ld.lld -Clink-self-contained=yes -Ctarget-feature=+crt-static"
      flags+=" -Clink-arg=--no-insert-timestamp" # without it no two builds have the same bytes
      flags+=" -Lnative=${sysroot%/*}/$RUSTUP_TOOLCHAIN-$target/lib/rustlib/$target/lib/self-contained"
    fi
    # LLVM 22 copies a 32 bit register on Apple CPUs as a 64 bit one that it marks as undefined. Then the outliner takes the
    # register of a live handle for the return address (5 places in the tsc). Without this feature the copy has 32 bits.
    [[ $target != aarch64-apple-darwin ]] || flags+=" -Ctarget-feature=-zcm-gpr64"
    gen+="$(llvm instrprof-atomic-counter-update-all)"
    use+="$(llvm "${opt[@]}")"
    ;;
esac

# build <name> <rustflags> [<rustc arguments>...]
build() {
  local name=$1 rustflags=$2 cargo=${RELEASE_CARGO:-$repo/scripts/run-cargo-capped.sh}
  shift 2
  echo "== $name build ($(date +%T))"
  CARGO_TARGET_DIR="$work/$name" TS_CARGO_SEPARATE_TARGET=1 TS_CARGO_SCCACHE=0 RUSTFLAGS="$rustflags" \
    "$cargo" rustc --profile goport --locked -p ts_goport --bin tsgo --features noembed --target "$target" \
    -Zbuild-std=std,panic_unwind -Zbuild-std-features=panic-unwind "$@" 2>&1 |
    grep -av '^Function in CSV file at line' > "$out/$name.log" || { tail -30 "$out/$name.log" >&2; exit 1; }
}

export LLVM_PROFDATA=$llvm/llvm-profdata$tool
if [[ -n ${RELEASE_PROFILES:-} ]]; then
  cp "$RELEASE_PROFILES"/{*.profdata,tiers.csv} "$out/"
  # With the profiles of another commit the build works, but the tsc is slower.
  build=$RELEASE_PROFILES/bin/BUILD.txt
  if [[ -f $build ]] && ! { grep -qx "commit $(git rev-parse HEAD)" "$build" && grep -q "^target $target," "$build"; }; then
    echo "warning: the profiles are of another build: $(head -2 "$build" | tr '\n' ' ')" >&2
  fi
else
  rm -f "$out"/*.profdata "$out/tiers.csv"
  scripts/goport/pgo-train.sh setup "$RELEASE_TRAIN"
  build gen "$flags $gen"
  scripts/goport/pgo-train.sh profile "$RELEASE_TRAIN" "$work/gen/$target/goport/tsgo$exe" "$out/ir.profdata" "$out/tiers.csv"
  rm -rf "$work/gen"
fi
build use "$flags $use" ${last[@]+"${last[@]}"}
missing=$(grep -ac 'no profile data available' "$out/use.log" || true)
known=$("$LLVM_PROFDATA" show "$out/ir.profdata" | sed -n 's/^Total functions: //p')
echo "$known functions in the profile, $missing without" # Linux: none without; macOS and Windows: some that nothing calls
((missing * 2 < known)) || { echo "error: the profile is not of this build" >&2; exit 1; }
cp "$work/use/$target/goport/tsgo$exe" "$out/tsgo.unstripped$exe"

# The shipped file: no symbol table (about 4 MB on Linux). The program headers must not move: Linux before 5.18 finds
# them from the first segment, and musl's static start reads PT_TLS there.
bin=$out/bin/tsgo$exe
cp "$out/tsgo.unstripped$exe" "$bin"
case $target in
  *-linux-musl)
    "$llvm/llvm-strip" --strip-all "$bin"
    cmp <("$llvm/llvm-readobj" --program-headers - < "$out/tsgo.unstripped") <("$llvm/llvm-readobj" --program-headers - < "$bin")
    ;;
  *-apple-darwin) /usr/bin/strip -x "$bin" ;; # local symbols; Apple's strip signs an arm64 file again
  *-windows-gnullvm) "$llvm/llvm-strip$tool" --strip-all "$bin" ;;
esac
"$here/copy-libs.sh" "$out/bin"
{
  echo "commit $(git rev-parse HEAD)$([[ -z $(git status --porcelain -- crates Cargo.toml Cargo.lock) ]] || echo " with changes")"
  echo "target $target, $(rustc -V)"
  echo "bytes $(wc -c < "$bin" | tr -d ' '), sha256 $({ sha256sum "$bin" || shasum -a 256 "$bin"; } 2> /dev/null | cut -d' ' -f1)"
} | tee "$out/bin/BUILD.txt"
