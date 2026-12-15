#!/usr/bin/env bash
# Builds the wasm module of the npm package npm/wasm: crates/ts_wasm for
# wasm32-wasip1 with the `wasm` size profile, then binaryen's wasm-opt, then
# a new function order for better compression (order-functions.mjs).
#
# usage: scripts/wasm/build.sh [out.wasm]   (default npm/wasm/ts_rust.wasm)
# env:   WASM_PROFILE    cargo profile (default wasm; release for a fast build)
#        WASM_RUSTFLAGS  added to RUSTFLAGS (default none)
#        WASM_OPT        wasm-opt flags (default: see `opt` below);
#                        "none" skips wasm-opt and the function order
# needs: rustup target add wasm32-wasip1; wasm-opt (binaryen 132 or later);
#        node; for the `wasm` profile also rustup component add rust-src llvm-tools
#
# The default is the smallest module. For checks that are a bit faster in a
# module that is 25% bigger: CARGO_PROFILE_WASM_OPT_LEVEL=s
set -euo pipefail
repo="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
out="${1:-$repo/npm/wasm/ts_rust.wasm}"
profile="${WASM_PROFILE:-wasm}"

cargo_cmd=(cargo)
# The capped runner needs a systemd user session (Linux hosts such as
# zbook). CI runners have systemd-run but no user session.
if [[ -z "${CI:-}" ]] && command -v systemd-run >/dev/null; then
  cargo_cmd=("$repo/scripts/run-cargo-capped.sh")
fi

# A cold cache has no registry paths to remap until Cargo downloads the sources.
"${cargo_cmd[@]}" fetch --locked --manifest-path "$repo/Cargo.toml"

rustflags="${WASM_RUSTFLAGS:-}"
cargo_args=()
link_args=()
target=wasm32-wasip1
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
# The features that rustc enables for wasm32-wasip1 by default.
features=(--enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext
  --enable-mutable-globals --enable-multivalue --enable-reference-types)
if [[ "$profile" == wasm ]]; then
  # The size settings. They are unstable, so a pinned stable toolchain
  # needs RUSTC_BOOTSTRAP=1 for them.
  export RUSTC_BOOTSTRAP=1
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
    -Cllvm-args=-force-remove-attribute=alwaysinline
    # A struct copy is one `memory.copy`, not a load and a store per word.
    -Cllvm-args=-max-store-memcpy=1 -Cllvm-args=-max-store-memmove=1
    # Loop strength reduction adds locals: larger code on wasm.
    -Cllvm-args=-disable-lsr
    # 16-byte constants and copies. No vector loops: they are larger.
    -Ctarget-feature=+simd128 -Cno-vectorize-loops -Cno-vectorize-slp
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
  target="$tmp/wasm32-wasip1.json"
  rustc -Zunstable-options --print target-spec-json --target wasm32-wasip1 |
    node -e 'const spec = JSON.parse(require("fs").readFileSync(0)); spec["obj-is-bitcode"] = true; console.log(JSON.stringify(spec))' >"$target"
  cargo_args+=(-Zjson-target-spec)
  "$(rustc --print target-libdir)/../bin/llvm-as" "$repo/scripts/wasm/int128.ll" -o "$tmp/int128.bc"
  link_args=("-Zpre-link-arg=$tmp/int128.bc" -Clink-arg=--undefined=fma -Clink-arg=--undefined=fmod
    -Clink-arg=--fatal-warnings -Clink-arg=--lto-O0 -Clink-arg=--lto-CGO2)
  for option in -target-abi=experimental-mv -max-store-memcpy=1 -max-store-memmove=1 -disable-lsr; do
    link_args+=(-Clink-arg=-mllvm "-Clink-arg=$option")
  done
  rustflags="${size_flags[*]}${rustflags:+ $rustflags}"
  features+=(--enable-simd)
fi
# -lmu: no code reads an address under 1024 (the stack is there), so an
# offset can move into a load or a store.
# --flatten --rereloop builds the control flow of each function again from
# its basic blocks, and the two -Oz runs then shrink it.
# -ocimfs 0: a function with one caller stays a function. The module is
# 0.2% larger, but gzip and brotli make it 1% smaller.
opt="${WASM_OPT:--lmu --flatten --rereloop -Oz -Oz -ocimfs 0}"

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

target_dir="${CARGO_TARGET_DIR:-$repo/target}"
built="$target_dir/wasm32-wasip1/$profile/ts_wasm.wasm"
mkdir -p "$(dirname "$out")"
# Both paths use `cargo rustc`, so the capped runner builds with the default
# toolchain, as CI and macOS do (it picks nightly only for `cargo build`).
cargo_rustc=("${cargo_cmd[@]}" rustc --profile "$profile" -p ts_wasm --lib --target "$target" "${cargo_args[@]}")
if [[ "$opt" == none ]]; then
  "${cargo_rustc[@]}"
  cp "$built" "$out"
else
  # order-functions.mjs needs the function names, so the link keeps them
  # (-C strip=debuginfo). Only the final crate gets the flag: a profile
  # change would change every crate's hash, so every symbol name and some
  # of the code.
  "${cargo_rustc[@]}" -- -C strip=debuginfo "${link_args[@]}"
  if ((${#link_args[@]})) && grep -qa 17compiler_builtins "$built"; then
    echo "error: the module calls compiler_builtins, which does not fit its ABI: see link_args and int128.ll" >&2
    exit 1
  fi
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
