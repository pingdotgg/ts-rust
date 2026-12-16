#!/usr/bin/env bash
# Builds the wasm module of the npm package npm/wasm: crates/ts_wasm for
# wasm32-wasip1 with the `wasm` size profile, then binaryen's wasm-opt, then
# a new function order for better compression (order-functions.mjs).
#
# usage: scripts/wasm/build.sh [out.wasm]   (default npm/wasm/ts_rust.wasm)
# env:   WASM_PROFILE    cargo profile (default wasm; release for a fast build)
#        WASM_RUSTFLAGS  added to RUSTFLAGS (default none)
#        WASM_OPT        wasm-opt flags (default: see `opt` below);
#                        "none" skips wasm-opt and the function order, and
#                        the module keeps its function names
# needs: rustup, node, patch. The script gets the pinned tools: the toolchain
#        of the `wasm` profile through rustup, and binaryen when wasm-opt is
#        not that version. With WASM_PROFILE=release the toolchain is yours:
#        rustup target add wasm32-wasip1
set -euo pipefail
repo="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
out="${1:-$repo/npm/wasm/ts_rust.wasm}"
profile="${WASM_PROFILE:-wasm}"
target_dir="${CARGO_TARGET_DIR:-$repo/target}"
mkdir -p "$target_dir/wasm-tools" "$(dirname "$out")"
tools="$(cd -- "$target_dir/wasm-tools" && pwd)"

cargo_cmd=(cargo)
# The capped runner needs a systemd user session (Linux hosts such as
# zbook). CI runners have systemd-run but no user session.
if [[ -z "${CI:-}" ]] && command -v systemd-run >/dev/null; then
  cargo_cmd=("$repo/scripts/run-cargo-capped.sh")
fi

# A cold cache has no registry paths to remap until Cargo downloads the sources.
"${cargo_cmd[@]}" fetch --locked --manifest-path "$repo/Cargo.toml"

rustflags="${WASM_RUSTFLAGS:-}"
cargo_args=(--profile "$profile" -p ts_wasm --lib)
# The link keeps the function names: order-functions.mjs and the check for
# compiler_builtins need them. Only the final crate gets the flag: a profile
# change would change every crate's hash, so every symbol name and some of
# the code.
link_args=(-Cstrip=debuginfo -Clink-arg=--fatal-warnings)
target=wasm32-wasip1
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
# The features that rustc enables for wasm32-wasip1 by default.
features=(--enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext
  --enable-mutable-globals --enable-multivalue --enable-reference-types)
if [[ "$profile" == wasm ]]; then
  # The size settings. They are unstable, so the pinned stable toolchain
  # needs RUSTC_BOOTSTRAP=1 for them. Its LLVM (23) is the first one with
  # -force-remove-attribute.
  export RUSTC_BOOTSTRAP=1 RUSTUP_TOOLCHAIN=1.100.1
  parts="$(rustup component list --installed 2>/dev/null || true)"
  [[ "$parts" == *llvm-tools* && "$parts" == *rust-src* && "$parts" == *rust-std-wasm32-wasip1* ]] ||
    rustup toolchain install "$RUSTUP_TOOLCHAIN" --no-self-update --profile minimal -c llvm-tools -c rust-src -t wasm32-wasip1
  if [[ "$(rustc --version)" != "rustc $RUSTUP_TOOLCHAIN "* ]]; then
    echo "error: $(command -v rustc) is not the rustc of rustup, so it is not Rust $RUSTUP_TOOLCHAIN" >&2
    exit 1
  fi
  # std.patch: a std without the code that only frees memory. Cargo builds
  # the std in the directory of this variable. The variable is for the tests
  # of Cargo, but the toolchain is pinned. Without it, the build needs a copy
  # of the whole toolchain. Cargo does not see a change in a std, so each
  # patch has its own directory.
  patch="$repo/scripts/wasm/std.patch"
  std="$(rustc --print sysroot)/lib/rustlib/src/rust/library"
  export __CARGO_TESTS_ONLY_SRC_ROOT="$tools/std-$RUSTUP_TOOLCHAIN-$(cksum <"$patch" | cut -d ' ' -f 1)"
  if [[ ! -d "$__CARGO_TESTS_ONLY_SRC_ROOT" ]]; then
    rm -rf "$tools"/std*
    cp -R "$std" "$tools/std"
    if ! patch -d "$tools/std" -p1 -F0 -s <"$patch"; then
      echo "error: $patch does not fit the std of Rust $RUSTUP_TOOLCHAIN ($std)" >&2
      exit 1
    fi
    mv "$tools/std" "$__CARGO_TESTS_ONLY_SRC_ROOT"
  fi
  # Build std for size, with a panic that is one trap: no panic text, no
  # location, no hook. A Go panic and a panic with a text for the user end
  # the run themselves (gopanic.rs `end_run`).
  cargo_args+=(-Zbuild-std=std,panic_abort -Zbuild-std-features=optimize_for_size -Zpanic-immediate-abort)
  export CARGO_PROFILE_WASM_PANIC=immediate-abort
  size_flags=(
    -Zlocation-detail=none
    # `{:?}` writes nothing. Only panic and debug texts use it.
    -Zfmt-debug=none
    # `inline(always)` is for native speed. Here each function is inlined
    # only when that makes the code smaller, also in std and in hashbrown.
    -Cllvm-args=-force-remove-attribute=alwaysinline -Cllvm-args=-inline-threshold=0
    # The cost of a call and of a load for that choice. The defaults (25 and
    # 0) give the same size, and a run takes 2% more instructions.
    -Cllvm-args=-inline-call-penalty=40 -Cllvm-args=-inline-memaccess-cost=5
    # A struct copy is one `memory.copy`, not a load and a store per word.
    -Cllvm-args=-max-store-memcpy=1 -Cllvm-args=-max-store-memmove=1
    # Loop strength reduction adds locals: larger code on wasm. So does a
    # value that moves out of a loop or into a branch, to compute it once.
    -Cllvm-args=-disable-lsr -Cllvm-args=-disable-licm-promotion
    -Cllvm-args=-enable-scalar-pre=false -Cllvm-args=-enable-load-pre=false
  )
  # The multivalue ABI: a function returns a pair (a slice, an Option) as
  # two wasm results, not through memory. rustc has no option for it, but
  # the linker takes LLVM's options when it makes the code. So rustc gives
  # the linker bitcode (`obj-is-bitcode`, after rustc's own LTO), and
  # `--lto-O0` only turns that into wasm. libc.a keeps the default ABI. A
  # call that does not fit is a "signature mismatch" of the linker, and
  # `--fatal-warnings` makes that an error.
  # compiler_builtins does not fit this ABI (int128.ll tells why), so no
  # function may come from it: int128.ll is first in the link, `fma` and
  # `fmod` come from libc.a, and there is a check after the link.
  target="$tools/wasm32-wasip1.json"
  rustc -Zunstable-options --print target-spec-json --target wasm32-wasip1 |
    node -e 'const spec = JSON.parse(require("fs").readFileSync(0)); spec["obj-is-bitcode"] = true; console.log(JSON.stringify(spec))' >"$target"
  cargo_args+=(-Zjson-target-spec)
  "$(rustc --print target-libdir)/../bin/llvm-as" "$repo/scripts/wasm/int128.ll" -o "$tools/int128.bc"
  link_args+=("-Zpre-link-arg=$tools/int128.bc" -Clink-arg=--undefined=fma -Clink-arg=--undefined=fmod
    -Clink-arg=--lto-O0 -Clink-arg=--lto-CGO2)
  for option in -target-abi=experimental-mv -max-store-memcpy=1 -max-store-memmove=1 -disable-lsr -disable-machine-cse; do
    link_args+=(-Clink-arg=-mllvm "-Clink-arg=$option")
  done
  rustflags="${size_flags[*]}${rustflags:+ $rustflags}"
fi
# -lmu: a constant under 1024 that is added to an address moves into the
# offset of the load or store. An add wraps around at 4 GiB, an offset does
# not, so no add may wrap around to an address under 1024. None does: only nil
# and the empty list are there (goport_cell/src/heap.rs), and their addresses
# are a handle of 0 or 8 and a constant.
# --flatten --rereloop builds the control flow of each function again from
# its basic blocks, and -O1 -Oz then shrink it.
# No local-cse: a value in a local in place of a second load makes the module
# 27 KB smaller, but 7 KB larger with brotli and 8 KB with gzip. The same for
# simplify-locals (a value moves to its only use): 10 KB smaller, but 1 KB and
# 2 KB larger.
# --generate-global-effects: the next passes know what a function changes.
# -ocimfs 20: a function with one caller stays a function, unless it is very
# small. gzip and brotli then find more matches.
opt="${WASM_OPT:--lmu --generate-global-effects -Oz --flatten --rereloop -O1 --generate-global-effects -Oz
  -ocimfs 20 --skip-pass=local-cse --skip-pass=simplify-locals}"
if [[ "$opt" != none && "$(wasm-opt --version 2>/dev/null)" != "wasm-opt version 134"* ]]; then
  binaryen=version_134.a
  case "$(uname -sm)" in
    "Linux x86_64") host=x86_64-linux sum=1d36402f83ccef82f7d53ed5cc4a1f55b73b4e9e141e469397cdcdc33d46f6dd ;;
    "Linux aarch64") host=aarch64-linux sum=9dee1c7735f4aaff2a18bd62b6087147f49dff66e709de436ffa7560a208c4df ;;
    "Darwin arm64") host=arm64-macos sum=59b85a599916ea2956cf2cd83d7daf26911b3aa695c2102bb1daf39b818d732c ;;
    "Darwin x86_64") host=x86_64-macos sum=d79456af91d338282f04bce729445c84da569442b91fb1f0eab2c94175ed99ac ;;
    *) echo "error: put wasm-opt of binaryen 134 on the PATH" >&2; exit 1 ;;
  esac
  if [[ ! -x "$tools/binaryen-$binaryen/bin/wasm-opt" ]]; then
    curl -fsSL -o "$tmp/binaryen.tar.gz" "https://github.com/WebAssembly/binaryen/releases/download/$binaryen/binaryen-$binaryen-$host.tar.gz"
    node -e 'const [file, sum] = process.argv.slice(1), { createHash } = require("crypto"), { readFileSync } = require("fs");
      if (createHash("sha256").update(readFileSync(file)).digest("hex") !== sum) throw new Error(`the hash of ${file} is not ${sum}`)' \
      "$tmp/binaryen.tar.gz" "$sum"
    tar -xzf "$tmp/binaryen.tar.gz" -C "$tools"
  fi
  PATH="$tools/binaryen-$binaryen/bin:$PATH"
fi

# The module keeps the source path of each panic location (not with the
# `wasm` profile). Map the paths that name the build host, as cargo's
# trim-paths does: the repo to relative paths, a registry crate to
# `<name>-<version>/...`, and the toolchain's library source to
# `/rustc/<commit>`. RUSTFLAGS splits at spaces, so a path with a space
# keeps its name.
sysroot="$(rustc --print sysroot)"
commit="$(rustc -vV | sed -n 's/^commit-hash: //p')"
remaps=("$repo/=" "$sysroot/lib/rustlib/src/rust=/rustc/$commit")
for registry in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/; do
  [[ -d "$registry" ]] && remaps+=("$registry=")
done
for remap in "${remaps[@]}"; do
  [[ "$remap" == *[[:space:]]* ]] || rustflags="${rustflags:+$rustflags }--remap-path-prefix=$remap"
done
export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }$rustflags"

built="$target_dir/wasm32-wasip1/$profile/ts_wasm.wasm"
# Both paths use `cargo rustc`, so the capped runner builds with the default
# toolchain, as CI and macOS do (it picks nightly only for `cargo build`).
"${cargo_cmd[@]}" rustc "${cargo_args[@]}" --target "$target" -- "${link_args[@]}"
if [[ "$profile" == wasm ]] && grep -qa 17compiler_builtins "$built"; then
  echo "error: the module calls compiler_builtins, which does not fit its ABI: see link_args and int128.ll" >&2
  exit 1
fi
if [[ "$opt" == none ]]; then
  cp "$built" "$out"
else
  # The order of the functions changes the compressed size a lot: at
  # 107d120d the order below saves 40 KB raw, 96 KB gzip and 22 KB brotli
  # (see order-functions.mjs). wasm-opt --reorder-functions made it worse.
  # 1. hide: names that keep wasm-opt's code the same as with no names.
  # 2. wasm-opt -g: optimize, and keep those names.
  # 3. key: name each function with its position in the new order.
  # 4. Reorder, and strip the names. -s 2 runs no pass, but lets the writer
  #    optimize the stack IR as the -Oz run did (else about 8 KB larger).
  node "$repo/scripts/wasm/order-functions.mjs" hide "$built" "$tmp/hidden.wasm"
  # shellcheck disable=SC2086
  wasm-opt $opt "${features[@]}" -g "$tmp/hidden.wasm" -o "$tmp/opt.wasm"
  node "$repo/scripts/wasm/order-functions.mjs" key "$tmp/opt.wasm" "$built" "$tmp/keyed.wasm"
  wasm-opt -s 2 --reorder-functions-by-name "${features[@]}" --strip-debug --strip-producers \
    "$tmp/keyed.wasm" -o "$out"
fi

# The module must not hold a mapped build path (see remaps above).
for remap in "${remaps[@]}"; do
  from="${remap%=*}"
  if [[ "$from" != *[[:space:]]* ]] && grep -qaF "${from%/}/" "$out"; then
    echo "error: $out holds the build path ${from%/}" >&2
    exit 1
  fi
done

size() { wc -c <"$1" | tr -d ' '; }
echo "built:  $(size "$built") bytes ($built)"
echo "output: $(size "$out") bytes ($out)"
echo "gzip:   $(gzip -9 -c "$out" | wc -c | tr -d ' ') bytes"
if command -v brotli >/dev/null; then
  echo "brotli: $(brotli -q 11 -w 24 -c "$out" | wc -c | tr -d ' ') bytes"
fi
