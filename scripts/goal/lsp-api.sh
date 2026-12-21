#!/usr/bin/env bash
# LSP, API, np-suite and editor checks of one tsgo build against Go, on a Boat box made from the snapshot `<prefix>-lsp72`. The Go
# version is the `target` of UPSTREAM.json (typescript@7.2.0-dev.20261208.1). Everything on the box comes from public sources.
#
# usage: scripts/goal/lsp-api.sh --bin TSGO  [options]   check a linux-x64 binary: a tsgo build, or the shipped tsc
#        scripts/goal/lsp-api.sh --tree DIR  [options]   push the worktree DIR, build tsgo on the box, check it
#        scripts/goal/lsp-api.sh help                    this text
# options:
#   --quick         the quick subset
#   --label NAME    name of the run (default: the tree or binary name and the time)
#   --box ID        use this running box, made from the current snapshot. Default: a new one, deleted at the end
#   --keep          keep the new box and print its id (boat delete ID --yes when you are done)
#   --out DIR       results (default: target/goal/evidence/lsp-api/<label>)
#   --profile P     cargo profile of --tree: release (default, the profile of correctness evidence) or goport
# time from the command to the verdict, with a new box: --quick 2 to 4 min, full 9 to 18 min. The CPU speed of Boat
# hosts differs by a factor of 2. --tree adds 1 to 2 min for the build
#
# What runs (box side: scripts/goal/lsp-api/run.py, which has the exact rules):
#   LSP     lsp_oracle.py: 6 batteries, 248,873 requests. Quick: 43,685 (b1, b4 and b5 on Query core, all fourslash,
#           all small cases)
#   API     api_oracle.py: the 13 batteries of candidate.sh, 706,204 requests. 517,068 of them are skipped, for Go
#           too: they need an earlier answer that is empty or of another kind. So about 189,100 are compared.
#           Quick: the 9 small ones, 66,646 requests, 22,037 compared
#   np      np-suite.sh: the 1,267 TypeScript API client tests of the pin (`test:only` without wasm and browser)
#   editor  ls_edit_bench.py as gate.sh runs it: memory and answers of 8 editor sessions. Quick: the long one on Query
# The script sees which kind of binary it gets. A binary with embedded libs is compared with Go built from source, the
# shipped tsc (libs in files beside it) with the tsc of npm.
#
# Verdict, printed last and saved as verdict.txt and verdict.json:
#   PASS (exit 0)   every request that Go answers the same way each time has Go's answer, every np test passes, and the
#                   editor memory is within its limits. Differences that main had at the last version too (`known`) and
#                   answers that Go varies on (`Go varies`) are listed, but not judged
#   FAIL (exit 1)   a difference that repeats, or a binary that does not start
#   CHECK (exit 3)  only differences that did not repeat. Read the listed rows
#   exit 2          a tool, the build or the box failed: no verdict
# lost-lsp.json and lost-api.json in the results list every lost request with its battery, trace, event and method.
# Look at one lost request on the box (use --keep), in /home/theo/Code/sandbox/ts-rust after . /home/theo/lsp-api/env.sh:
#   python3 scripts/goport/lsp_oracle.py show --out-root target/continuation-r97-goport/ls-oracle/battery \
#     --label LABEL --battery B --trace T --event N        (API: api_oracle.py show, without --out-root)
#
# The base is Go itself. When a build of ours is good enough, it can be the base: then each request that this build gets right
# is protected, and all its other answers are compared too. About 40 min for one kind of binary (TSC: a tsgo with embedded libs,
# or a shipped tsc):
#   scripts/goal/lsp-api.sh --bin TSC --keep --label new-base     (it shows what this build does not get right)
#   boat scp TSC ID:/home/theo/lsp-api/ours && boat extend ID --hours 3
#   boat exec ID --timeout 0 -- '. /home/theo/lsp-api/env.sh; OURS_COMMIT=SHA OURS_TSC=/home/theo/lsp-api/ours
#     bash /home/theo/Code/sandbox/ts-rust/scripts/goal/lsp-api/setup-box.sh baseline-ours pack'
#   boat snapshot ID <prefix>-lsp72
# The next Go version: scripts/goal/lsp-api/setup-box.sh next (help text there), on a box from this snapshot.
# The snapshot from nothing: scripts/goal/lsp-api/setup-box.sh (help text there).
set -euo pipefail
export PATH="$HOME/.local/bin:$HOME/.ascii/bin:$PATH"
repo=$(cd "$(dirname "$0")/../.." && pwd)
main=$(dirname "$(git -C "$repo" rev-parse --path-format=absolute --git-common-dir)") # results go to the main checkout
prefix=$(cat "$main/target/goal/boxes/prefix" 2>/dev/null || echo ts-rust)
snap=$prefix-lsp$(python3 "$repo/scripts/upstream/pin.py" show target | jq -er .boat) || { echo "lsp-api.sh: no snapshots for this Go version" >&2; exit 2; }
bin='' tree='' quick='' label='' box='' keep=0 out='' profile=release
usage() { sed -n '2,/^set -euo/p' "$repo/scripts/goal/lsp-api.sh" | sed '$d; s/^# \{0,1\}//'; }
die() { echo "lsp-api.sh: $*" >&2; exit 2; }
while (($#)); do
  case $1 in
    help | -h | --help) usage; exit 0 ;;
    --quick) quick=--quick ;;
    --keep) keep=1 ;;
    --bin | --tree | --label | --box | --out | --profile)
      [[ $# -ge 2 ]] || die "$1 needs a value"
      printf -v "${1#--}" %s "$2"
      shift ;;
    *) die "unknown argument $1 (try help)" ;;
  esac
  shift
done
[[ -n $bin && -z $tree || -z $bin && -n $tree ]] || die "give --bin or --tree (try help)"
[[ -z $bin || -x $bin ]] || die "$bin is not an executable file"
[[ -z $tree || -f $tree/crates/ts_goport/Cargo.toml ]] || die "$tree is not a worktree of this repo"
[[ $profile == release || $profile == goport ]] || die "--profile is release or goport"
if [[ -z $label ]]; then label=$(basename "$(realpath "${tree:-$bin}")")-$(date +%m%d-%H%M%S); fi
[[ $label =~ ^[A-Za-z0-9._-]+$ ]] || die "a label has letters, digits, '.', '_' and '-' only"
out=${out:-$main/target/goal/evidence/lsp-api/$label}
[[ ! -e $out ]] || die "$out exists"

start=$SECONDS made=''
say() { echo "[$((SECONDS - start))s] $*"; }
stage=$(mktemp -d)
cleanup() {
  rm -rf "$stage"
  if [[ -n $made ]]; then
    if ((keep)); then say "box $box kept: boat delete $box --yes when you are done"; else boat delete "$box" --yes > /dev/null 2>&1 && say "box $box deleted"; fi
  fi
}
trap cleanup EXIT

# on_box CMD: runs CMD on the box, prints its output live, returns its exit code (the command survives network cuts).
on_box() {
  boat exec "$box" --timeout 0 -- ". /home/theo/lsp-api/env.sh; $1" | jq -rj --unbuffered 'select(.type == "stdout" or .type == "stderr") | .data'
}

if [[ -z $box ]]; then
  box=$(boat new --name "$prefix-lsp-$label" --type xlarge --from "$snap" --ttl 10800 --json | jq -r 'select(.event == "ready").id')
  [[ $box == bx_* ]] || die "no box"
  made=1
  say "box $box ready"
fi
# Boat restores the files of a new box in the background, through a slow file system. A process that starts before the
# end stays on it: a quick run then takes 9 minutes. The restore ends after about 30 s.
on_box 'for _ in $(seq 900); do mount | grep -q " on /home/theo type fuse" || exit 0; sleep 1; done; exit 1' || die "the restore of the box does not end"
[[ -z $made ]] || say "files restored"

# The binary and the current box-side scripts go in one archive.
mkdir -p "$stage/goal"
cp -r "$repo/scripts/goal/lsp-api" "$stage/goal/lsp-api"
[[ -z $bin ]] || cp "$bin" "$stage/tsgo"
tar -C "$stage" -czf "$stage/up.tgz" goal ${bin:+tsgo}
boat scp "$stage/up.tgz" "$box:/tmp/lsp-api-$label.tgz" --json > /dev/null
on_box "set -e; d=/home/theo/lsp-api/bins/$label; mkdir -p \$d; tar -C \$d -xzf /tmp/lsp-api-$label.tgz; rm /tmp/lsp-api-$label.tgz
  rm -rf /home/theo/Code/sandbox/ts-rust/scripts/goal/lsp-api; mv \$d/goal/lsp-api /home/theo/Code/sandbox/ts-rust/scripts/goal/lsp-api; rmdir \$d/goal" || die "upload failed"
if [[ -n $tree ]]; then
  # The box has a warm build of this repo in /home/theo/cand. The old sources go first (a push does not delete), and every
  # pushed file gets a new time, so cargo cannot take an old build for a file with an older time.
  on_box 'cd /home/theo/cand && find . -mindepth 1 -maxdepth 1 ! -name target ! -name .git -exec rm -rf {} +' || die "cannot clear the box tree"
  boat push "$box" "$tree" --to /home/theo/cand --json > /dev/null || die "push failed"
  say "pushed $tree ($(git -C "$tree" rev-parse --short=12 HEAD)$([[ -z $(git -C "$tree" status --porcelain) ]] || echo ', with local changes'))"
  on_box "set -e; cd /home/theo/cand; find . -path ./target -prune -o -path ./.git -prune -o -type f -print0 | xargs -0 touch
    RUSTUP_TOOLCHAIN=1.95.0 TS_CARGO_NIGHTLY=0 TS_CARGO_INCREMENTAL=0 scripts/run-cargo-capped.sh build --profile $profile --locked -p ts_goport --bin tsgo > /home/theo/lsp-api/logs/build-$label.log 2>&1 \
      || { grep -E '^error' -A12 /home/theo/lsp-api/logs/build-$label.log | head -60; exit 1; }
    cp target/$profile/tsgo /home/theo/lsp-api/bins/$label/tsgo" || die "the build failed"
  say "built tsgo ($profile)"
fi
rc=0
on_box "python3 /home/theo/Code/sandbox/ts-rust/scripts/goal/lsp-api/run.py check --bin /home/theo/lsp-api/bins/$label/tsgo --label $label $quick" || rc=$?
mkdir -p "$out"
if on_box "tar -C /home/theo/lsp-api/runs/$label -czf /tmp/$label.tgz ."; then
  boat scp "$box:/tmp/$label.tgz" "$stage/down.tgz" --json > /dev/null && tar -C "$out" -xzf "$stage/down.tgz"
fi
say "results in $out"
# The exit code comes from the verdict file: a box that goes away in the middle also gives exit code 1.
verdict=$(sed -n 's/^VERDICT: \([A-Z]*\).*/\1/p' "$out/verdict.txt" 2> /dev/null | tail -n 1) || true
case $verdict in PASS) want=0 ;; FAIL) want=1 ;; CHECK) want=3 ;; *) die "no verdict: the check on the box ended with code $rc" ;; esac
((rc == want)) || die "the verdict is $verdict, but the check on the box ended with code $rc"
exit "$rc"
