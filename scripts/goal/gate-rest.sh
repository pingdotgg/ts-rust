#!/usr/bin/env bash
# gate-rest.sh: the three stages of the gate that no other script of scripts/goal covers, for any number of builds
# against Go. It runs on a Boat box from the snapshot `<prefix>-gate72`. All its inputs come from public sources
# (gate-rest/setup.sh makes them). The Go version is the `target` of UPSTREAM.json (typescript@7.2.0-dev.20261208.1), or
# GOPORT_PIN=<key>: GOPORT_PIN=3e9236361fa9 is TypeScript 7.1.0-beta with the snapshot `<prefix>-gate`.
#
# usage: scripts/goal/gate-rest.sh --bin NAME=PATH [--bin NAME=PATH...] [options] [TEXT...]
#        scripts/goal/gate-rest.sh --new-snapshot      makes the snapshot for the target again, from `<prefix>-gate` (6 min)
# PATH: a linux-x64 tsc or tsgo, or a folder with it (tsc or tsgo, and goport_typesyms for the stage typesyms). For
#   goport_typesyms: cargo build --release -p ts_goport --bin tsgo --bin goport_typesyms (scripts/goal/box.sh does it).
#   A build with the name `main` is the base: the last lines then show what the others lose against it. main itself follows
#   an older TypeScript. So give an earlier build of the 7.2 branch that name, or none: Go alone is the judge.
# TEXT: only the items that contain one of these texts, for example build/hono or typesyms/zod/one
# options:
#   --stages LIST    some of typesyms,build,editor (default: all three)
#   --no-fast        not the fast mode. Default: each build runs two times, NAME and NAME+fast
#   --label NAME     name of the run (default: the time)
#   --out DIR        where the results go (default: target/goal/evidence/gate-rest/LABEL)
#   --box ID         a running box from the snapshot. Default: a new one, deleted at the end
#   --keep           keeps the new box and prints its id (boat delete ID --yes when you are done)
#
# The stages (box side: gate-rest/run.py and gate-rest/STAGE_stage.py, their headers have the rules):
#   typesyms  the type and the symbol of each node of Query core, Hono, Effect, Zod and ts-pattern, as text, with 4
#             checkers, 1 checker and 8 checkers (fast mode)
#   build     tsc -b on Hono, Query, typescript-eslint, Effect and the small repo of gate-rest/mini.txt: 52 steps (cold,
#             edits, type errors and repairs, other options, lost outputs, build info of other versions, --clean,
#             --force, --dry, --stopBuildOnErrors...). Exit code, text, and each written file, byte by byte
#   editor    sessions of the language server on Query core and Hono: typing, errors and repairs, imports, 1,000 edits.
#             The answers, and the memory: at most 1.58 (Query core) and 1.28 (Hono) MiB for each edit
#
# Time: about 15 minutes for all stages with two builds, 6 minutes for `--stages build`.
# It prints one line for each item: MATCH or DIFF, the item, the folder with the two outputs, the builds that are equal
# to Go, and what differs in the others. Then the totals of each build, and what each build loses against `main`.
# Exit code: 0 no build differs from Go, 1 a difference, 2 the box or a tool failed.
set -euo pipefail
export PATH="$HOME/.local/bin:$HOME/.ascii/bin:$PATH" BOAT_NO_UPDATE=1
repo=$(cd "$(dirname "$0")/../.." && pwd)
main=$(dirname "$(git -C "$repo" rev-parse --path-format=absolute --git-common-dir)") # results go to the main checkout
prefix=$(cat "$main/target/goal/boxes/prefix" 2>/dev/null || echo ts-rust)
bins=() pass=() label='' out='' box='' keep=0 snapshot=0 H=/home/theo
usage() { sed -n '2,/^set -euo/p' "$repo/scripts/goal/gate-rest.sh" | sed '$d; s/^# \{0,1\}//'; }
die() { echo "gate-rest.sh: $*" >&2; exit 2; }
while (($#)); do
  case $1 in
    help | -h | --help) usage; exit 0 ;;
    --no-fast) pass+=(--no-fast) ;;
    --keep) keep=1 ;;
    --new-snapshot) snapshot=1 ;;
    --bin | --stages | --label | --out | --box)
      [[ $# -ge 2 ]] || die "$1 needs a value"
      case $1 in --bin) bins+=("$2") ;; --stages) pass+=(--stages "$2") ;; *) printf -v "${1#--}" %s "$2" ;; esac
      shift ;;
    -*) die "unknown option $1 (try help)" ;;
    *) pass+=("$1") ;;
  esac
  shift
done
((snapshot || ${#bins[@]})) || die "give --bin NAME=PATH (try help)"
label=${label:-$(date +%m%d-%H%M%S)}
[[ $label =~ ^[A-Za-z0-9._-]+$ ]] || die "a label has letters, digits, '.', '_' and '-' only"
out=${out:-$main/target/goal/evidence/gate-rest/$label}
[[ ! -e $out ]] || die "$out exists"

pin=$(python3 "$repo/scripts/upstream/pin.py" show "${GOPORT_PIN:-target}" | jq -er 'select(.boat != null)') || die "no snapshots for this Go version"
snap=$prefix-gate$(jq -r .boat <<< "$pin")

start=$SECONDS made=''
say() { echo "[$((SECONDS - start))s] $*"; }
stage=$(mktemp -d)
cleanup() {
  rm -rf "$stage"
  [[ -n $made ]] || return 0
  if ((keep)); then say "box $box stays: boat delete $box --yes when you are done"
  else boat delete "$box" --yes > /dev/null 2>&1 && say "box $box deleted"; fi
}
trap cleanup EXIT

# on_box CMD: a bash command on the box. It prints the output live and returns the exit code of the command.
on_box() {
  boat exec "$box" --timeout 0 --stream --json -- "bash -c $(printf %q "export HOME=$H; [[ ! -f $H/gate/env.sh ]] || . $H/gate/env.sh; $1")" |
    jq -rj --unbuffered 'if .type == "stdout" or .type == "stderr" then .data else empty end'
  return "${PIPESTATUS[0]}"
}

# The scripts and the builds, in one archive.
mkdir -p "$stage/gate-rest" "$stage/in"
cp "$repo"/scripts/goal/gate-rest/* "$repo/scripts/goport/ls_edit_bench.py" "$stage/gate-rest/"
args=()
for spec in "${bins[@]}"; do
  name=${spec%%=*} path=${spec#*=}
  [[ $spec == *=* && $name =~ ^[A-Za-z0-9._-]+$ && ! -e $stage/in/$name ]] || die "--bin $spec: give NAME=PATH, each name one time"
  [[ $name != go ]] || die "--bin $spec: go is the name of the base in the results, take another one"
  tsc=$path
  if [[ -d $path ]]; then tsc=$path/tsc; [[ -f $tsc ]] || tsc=$path/tsgo; fi
  [[ -f $tsc && -x $tsc ]] || die "--bin $spec: no executable tsc or tsgo"
  mkdir "$stage/in/$name"
  cp "$tsc" "$stage/in/$name/tsc"
  if [[ -d $path && -f $path/goport_typesyms ]]; then cp "$path/goport_typesyms" "$stage/in/$name/"; else say "$name has no goport_typesyms: no stage typesyms for it"; fi
  args+=(--bin "$name=$H/gate/in/$name")
done
tar -C "$stage" -czf "$stage/up.tgz" gate-rest in

if [[ -z $box ]]; then
  from=$snap
  ((!snapshot)) || from=$prefix-gate
  box=$(boat new --name "$prefix-gate-$label" --type xlarge --from "$from" --ttl 10800 --json | jq -r 'select(.event == "ready").id')
  [[ $box == bx_* ]] || die "no box"
  made=1
  say "box $box ready"
fi
# Boat restores the files of a new box in the background, through a slow file system: wait for the end of it.
on_box 'for _ in $(seq 900); do mount | grep -q " on /home/theo type fuse" || exit 0; sleep 1; done; exit 1' || die "the restore of the box does not end"
boat scp "$stage/up.tgz" "$box:/tmp/gate-rest.tgz" --json > /dev/null || die "upload failed"
on_box "mkdir -p $H/gate && cd $H/gate && rm -rf gate-rest in && tar -xzf /tmp/gate-rest.tgz" || die "upload failed"
say "files are on the box"

if ((snapshot)); then
  on_box "$(jq -r '"COMMIT=\(.commit) NPM=\(.npm)"' <<< "$pin") bash $H/gate/gate-rest/setup.sh" || die "setup.sh failed"
  boat snapshot "$box" "$snap"
  exit 0
fi
rc=0
on_box "python3 $H/gate/gate-rest/run.py ${args[*]} ${pass[*]} --out $H/gate/out/$label" | sed -u "s#$H/gate/out/$label#$out#g" || rc=$?
mkdir -p "$out"
on_box "tar -C $H/gate/out/$label -czf /tmp/gate-rest-out.tgz ." && boat scp "$box:/tmp/gate-rest-out.tgz" "$stage/down.tgz" --json > /dev/null &&
  tar -C "$out" -xzf "$stage/down.tgz" || die "no results from the box"
sed -i "s#$H/gate/out/$label#$out#g" "$out/report.txt"
say "results: $out (report.txt, results.json, and a folder for each item)"
case $(tail -n 1 "$out/report.txt") in PASS) exit 0 ;; FAIL) exit 1 ;; *) die "the run on the box ended with code $rc" ;; esac
