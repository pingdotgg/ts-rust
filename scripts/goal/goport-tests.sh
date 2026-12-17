#!/usr/bin/env bash
# goport-tests.sh: the protected goport tests of a lane on a Boat box, compared per name with main.
#
# usage: scripts/goal/goport-tests.sh <lane> [options]
#   --tree DIR       the worktree to test (default: as `box.sh push`: the last one, target/wt/<lane>, the cwd)
#   --evidence       the exact protected procedure (8 to 14 minutes): build-goport-tests.sh and goport-tests.sh as
#                    they are, with the shipped toolchain and one instance. For the final revision.
#                    Default: the fast mode below (5 to 8 minutes; a new box adds 1 to 2)
#   --run N          run N of the same source (default 1): to run a source again
#   --base FILE      the base results.json (default: target/goal/baseline/goport-tests/results.json, from main)
#   --name-map TSV   moved, renamed and removed tests, with evidence (format: scripts/goport/compare-tests.py help).
#                    Give it again for a second map
#   --out DIR        default: target/goal/lanes/<lane>/goport-tests/<source tree>-<mode>-<run>
#   --delete         delete the box at the end. Default: it stays, so the next build is incremental
#
# Verdict of compare-tests.py: PASS (exit 0) when every name that is ok in the base is ok here. FAIL (exit 1): a name
# is lost, absent or unrun; the list has the first message of each. Exit 2: no verdict (push, build or run failed).
# One test of main can fail in the load of the fast mode, more often on a slow host (3 of 32 runs):
# project_lsp::session_test::a_short_auto_import_warm_clone_clears_the_slow_mark needs one attempt under 5 ms. So the
# fast mode runs lost tests of go_baselines three times more, alone, and prints the results: `ok ok ok` for this flake,
# `failed failed failed` for a real loss. The verdict stays FAIL: the loss counts until a reviewer accepts it as this
# flake. Read the names, not the count: 770 names of go_baselines_reference follow from each lost test of go_baselines.
# When the call stops before the end (a tool limit of 10 minutes), start the same command again: it finds the run on
# the box and waits for it. One run at a time per lane. `box.sh delete <lane>-test` stops it.
#
# The box is the lane <lane>-test of box.sh, from the snapshot <prefix>-test72. The source is the files of the worktree,
# committed or not: the box makes a commit of them, and its git tree must equal the tree of the worktree.
# The Go version is the one of box.sh: `target` of UPSTREAM.json, or GOPORT_PIN=<key> (3e9236361fa9 has the snapshot
# <prefix>-test). The base is a run at TypeScript 7.1.0-beta, so a run at 7.2 needs the map of what Go renamed or removed.
#
# Fast mode. The tests, the plan of the binaries, the runner and the compare are the protected ones:
#   build  build-goport-tests.sh with cargo-fast (box.sh) as its cargo: other compiler settings, incremental
#   run    goport-tests.sh as it is, one instance for each group of suites, at the same time. The suites with
#          real-time limits run at the end, without other load. The results are merged
#
# One suite while you edit (no verdict), on the same box, after box.sh push <lane>-test:
#   box.sh -l <lane>-test run 'cargo-fast test --release -p goport_core --lib checker::'
#   box.sh -l <lane>-test run 'COMPILER_RUNNER_JOBS=16 COMPILER_RUNNER_FILTER=local/compiler/abstract \
#     cargo-fast test --release -p ts_goport --test go_baselines -- --exact compiler_runner::test_local'
set -euo pipefail

self=$(realpath -- "${BASH_SOURCE[0]}")
repo=/home/theo/Code/sandbox/ts-rust # on the box
fail() { echo "goport-tests.sh: $*" >&2; exit 2; }

# ---- on the box ------------------------------------------------------------------------------------------------

# Suites with real-time limits (tsgo_stdio_end: a run must end in 2 s, a call in 25 ms), signals or file watches.
timing=(build_watch_parses early_emit emit_context fswatch_linux go_nil_signal jemalloc_layout stat_cache tsgo_fast
  tsgo_launch tsgo_panic_hook tsgo_stdio_end tsgo_watch_signal)

# box_build MODE TESTBIN
box_build() {
  if [[ $1 == evidence ]]; then
    scripts/goport/build-goport-tests.sh "$repo" "$2"
    return
  fi
  # build-goport-tests.sh calls scripts/run-cargo-capped.sh of the git repo that it is in. A copy in another repo,
  # with cargo-fast at that path, keeps its plan, its checks and the layout of the test bin dir.
  local r=/home/theo/goal/fastroot
  [[ -d $r/.git ]] || git init -q $r
  mkdir -p $r/scripts/goport
  cp scripts/goport/{build-goport-tests.sh,purge-foreign-fingerprints.py} $r/scripts/goport/
  ln -sfn /home/theo/goal/cargo-fast $r/scripts/run-cargo-capped.sh
  $r/scripts/goport/build-goport-tests.sh "$repo" "$2" || return
  echo "$(rustc +nightly --version), cargo-fast" > "$2/TOOLCHAIN"
}

# group NAME SUITE...: a test bin dir with only these suites (hard links, with their SUITES and bins.sha256).
group() {
  local d=$part/$1.bin s
  shift
  mkdir -p "$d"
  cp -al "$tb/relbin" "$d/relbin"
  cp "$tb"/{COMMIT,BUILD_ROOT,BUILD_TARGET} "$d/"
  for s in "$@"; do
    ln "$tb/$s" "$d/$s"
    grep -P "^$s\t" "$tb/SUITES" >> "$d/SUITES"
    grep -P "  $s\$" "$tb/bins.sha256" >> "$d/bins.sha256"
  done
  grep '  relbin/' "$tb/bins.sha256" >> "$d/bins.sha256"
  (cd "$d" && sha256sum SUITES >> bins.sha256)
}
instance() {
  local t=$SECONDS
  scripts/goport/goport-tests.sh "$part/$1.bin" "$part/$1" --jobs 5 > "$part/$1.log" 2>&1 || true
  echo "$1: $((SECONDS - t)) s, $(tail -1 "$part/$1.log")"
}

# box_split TESTBIN OUT: goport-tests.sh in groups.
box_split() {
  local all rest g
  tb=$1 part=$2/part
  mkdir -p "$part" "$2/logs"
  all=$(cut -f1 "$tb/SUITES")
  mapfile -t timing < <(grep -xF -f <(printf '%s\n' "${timing[@]}") <<< "$all")
  # The heavy ones. goport_core_lib and ts_goport_lib stay together: the runner takes lib_snapshot from one of them.
  mapfile -t rest < <(grep -vxF -f <(printf '%s\n' "${timing[@]}" go_baselines effect_cases goport_core_lib ts_goport_lib) <<< "$all")
  group baselines go_baselines
  group effect effect_cases
  group core goport_core_lib ts_goport_lib
  group rest "${rest[@]}"
  # The first pin.py run on a new box makes a folder. Two at the same time stop there (FileExistsError).
  python3 scripts/upstream/pin.py exec -- true || true
  for g in baselines effect core rest; do instance $g & done
  wait
  for g in "${timing[@]}"; do group "$g" "$g"; done
  for g in "${timing[@]}"; do instance "$g" & done
  wait
  python3 - "$tb" "$2" "$all" << 'PY'
import glob, hashlib, json, os, shutil, sys
tb, out, planned = sys.argv[1], sys.argv[2], sys.argv[3].split()
doc = None
for path in sorted(glob.glob(out + '/part/*/results.json')):
    d = json.load(open(path, encoding='utf-8', errors='surrogateescape'))
    doc = doc or {**d, 'suites': {}, 'incomplete': []}
    if doc['suites'].keys() & d['suites'].keys() or (d['pin'], d['source']['tree']) != (doc['pin'], doc['source']['tree']):
        sys.exit(f'{path}: a suite of another part, or another source')
    doc['suites'].update(d['suites'])
    doc['incomplete'] += d['incomplete']
    for f in glob.glob(os.path.dirname(path) + '/logs/*'):
        shutil.move(f, out + '/logs/')
    for f in glob.glob(os.path.dirname(path) + '/*.t*'):  # the tsv files and go_baselines.track
        shutil.move(f, out)
missing = [s for s in planned if s not in (doc or {'suites': {}})['suites']]
if missing:
    sys.exit('no results of ' + ' '.join(missing))
doc['source']['testbinSha256'] = hashlib.sha256(open(tb + '/bins.sha256', 'rb').read()).hexdigest()
doc['suites'] = dict(sorted(doc['suites'].items()))
doc['incomplete'].sort()
with open(out + '/results.json', 'w', encoding='utf-8', errors='surrogateescape') as f:
    json.dump(doc, f, indent=1, ensure_ascii=False)
    f.write('\n')
PY
}

# box_run MODE DIR: build, run, and DIR/pack with the results and the logs.
box_run() {
  local mode=$1 d=$2 rc=0
  mkdir -p "$d/pack"
  exec > "$d/pack/run.log" 2>&1
  echo "source commit $(git rev-parse HEAD), $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2 | xargs), build ($mode) $(date -u +%T)"
  box_build "$mode" "$d/testbin" > "$d/pack/build.log" 2>&1 || rc=$?
  if ((rc)); then
    tail -3 "$d/pack/build.log"
    grep -hE -A 14 '^error' "$d"/testbin.new/logs/*.log | head -120 || true
    exit 3
  fi
  echo "built $(wc -l < "$d/testbin/SUITES") test binaries, run $(date -u +%T)"
  if [[ $mode == evidence ]]; then
    scripts/goport/goport-tests.sh "$d/testbin" "$d/out" --jobs 2 > "$d/pack/tests.log" 2>&1 || rc=$?
    grep -E ' exit=' "$d/pack/tests.log" | sed 's/test result: //; s/ 0 measured;//' || true
  else
    box_split "$d/testbin" "$d/out" || rc=$?
  fi
  mv "$d"/testbin/{COMMIT,TREE,TOOLCHAIN,SUITES,bins.sha256} "$d/pack/"
  mv "$d"/out/{results.json,logs,*.t*} "$d/pack/" || rc=4
  rm -rf "$d/testbin" "$d/out"
  echo "end $(date -u +%T)"
  exit $rc
}

case ${1:-help} in
  help | -h | --help) sed -n '2,/^set -euo/p' "$self" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
  _build) box_build "$2" "$3"; exit ;;
  _run) box_run "$2" "$3" ;;
esac

# ---- here ------------------------------------------------------------------------------------------------------

# One brace group: an edit of this file does not change a running copy.
{
here=$(dirname "$self")
main=$(dirname "$(git -C "$here" rev-parse --path-format=absolute --git-common-dir)")
lane=$1 mode=fast run=1 tree='' out='' maps=() delete=0 base=$main/target/goal/baseline/goport-tests/results.json
[[ $lane == [A-Za-z0-9]* ]] || fail "the first argument is the lane (goport-tests.sh help)"
shift
while (($#)); do
  case $1 in
    --evidence) mode=evidence; shift ;;
    --delete) delete=1; shift ;;
    --tree) tree=$2; shift 2 ;;
    --run) run=$2; shift 2 ;;
    --base) base=$(realpath "$2"); shift 2 ;;
    --name-map) maps+=("$(realpath "$2")"); shift 2 ;;
    --out) out=$(realpath -m "$2"); shift 2 ;;
    *) fail "unknown option $1 (goport-tests.sh help)" ;;
  esac
done
[[ -s $base ]] || fail "no base $base"
b=$lane-test boxes=$main/target/goal/boxes
box() { "$here/box.sh" -l "$b" "$@"; }

# source_tree DIR: the git tree of the files of a worktree. Its index and its object store do not change.
source_tree() {
  local t
  t=$(mktemp -d)
  mkdir "$t/objects"
  cp "$(git -C "$1" rev-parse --path-format=absolute --git-path index)" "$t/index"
  (
    cd "$1"
    GIT_ALTERNATE_OBJECT_DIRECTORIES=$(git rev-parse --path-format=absolute --git-path objects)
    export GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_INDEX_FILE=$t/index GIT_OBJECT_DIRECTORY=$t/objects
    git add -A && git write-tree
  )
  rm -rf "$t"
}

if [[ -z $tree ]]; then
  if [[ -s $boxes/$b.tree ]]; then tree=$(< "$boxes/$b.tree")
  elif [[ -d $main/target/wt/$lane ]]; then tree=$main/target/wt/$lane
  else tree=$(git rev-parse --show-toplevel); fi
fi
src=$(source_tree "$tree") ran=0
name=${src:0:12}-$mode-$run
out=${out:-$main/target/goal/lanes/$lane/goport-tests/$name}
if [[ ! -s $out/results.json ]]; then
  [[ -s $boxes/$b ]] || box new "$b"
  # The run on the box: none, running or ended. A push during a run would change its source.
  state=$(box run "cat /home/theo/jobs/tests.run 2> /dev/null || echo none; [[ -e /home/theo/jobs/tests.rc ]] && echo ended || echo runs") || fail "box $b does not answer: box.sh delete $b, then start again"
  if [[ ${state%%$'\n'*} != "$name" ]]; then
    [[ $state == none* || $state == *ended ]] || fail "$b still runs ${state%%$'\n'*}: wait for it, or stop it with box.sh delete $b"
    box push "$b" "$tree"
    box put "$self" /home/theo/goal/goport-tests.sh
    box run "git add -A && git -c user.name=box -c user.email=box@box commit -q --allow-empty -m '$name' && git rev-parse HEAD^{tree}" > /dev/null
    got=$(box run 'git rev-parse HEAD^{tree}')
    [[ $got == "$src" ]] || fail "the box has the tree $got, the worktree is $src (did a file change during the push?)"
    box job tests "echo $name > /home/theo/jobs/tests.run; bash /home/theo/goal/goport-tests.sh _run $mode /home/theo/t/$name" > /dev/null
    echo "started $name on $b"
  fi
  # A run whose processes are gone (killed, or the box started again) gives no code: it gets code 137 here.
  while :; do
    rc=0
    box run "timeout 500 bash -c 'n=0; until [[ -e /home/theo/jobs/tests.rc ]]; do
      if pgrep -f \"[g]oport-tests.sh _run\" > /dev/null; then n=0; elif ((++n > 3)); then echo 137 > /home/theo/jobs/tests.rc; fi
      sleep 2; done' || exit 75; exit \$(cat /home/theo/jobs/tests.rc)" || rc=$?
    ((rc == 75)) || break
    echo "$name still runs ($(box run "tail -n 1 /home/theo/t/$name/pack/run.log"))"
  done
  mkdir -p "$out"
  box get "/home/theo/t/$name/pack/" "$out/" || fail "the run ended with code $rc, and $b gives no results of $name (--run 2 starts the same source again)"
  cat "$out/run.log"
  ((rc == 0)) || fail "the run ended with code $rc: see $out/build.log and run.log (--run 2 starts the same source again)"
  ran=1
  printf 'tree %s\nhead %s\nworktree %s\n' "$src" "$(git -C "$tree" rev-parse HEAD)" "$tree" > "$out/SOURCE"
fi
((delete == 0)) || [[ ! -s $boxes/$b ]] || "$here/box.sh" delete "$b"

# Tests and test tools that differ from the source of the base: a change there can hide a loss.
from=$(jq -r .source.commit "$base")
git -C "$tree" cat-file -e "$from^{commit}" 2> /dev/null || from=main
changed=$(git -C "$tree" diff --name-only "$from" -- crates/ts_goport/tests UPSTREAM.json scripts/goport scripts/upstream \
  scripts/run-cargo-capped.sh 'crates/ts_goport/**/*test*.rs' | grep -v '^scripts/goport/README.md$' || true)
[[ -z $changed ]] || echo "changed against ${from:0:9}, review them: $(wc -l <<< "$changed") test files or test tools: $(head -8 <<< "$changed" | xargs)"

rc=0
map=()
if ((${#maps[@]})); then
  # compare-tests.py takes one map, and a header only as its first line. A new name of one map can be an old name of
  # a map after it: then the test has the name of the last one.
  python3 - "${maps[@]}" > "$out/name-map.tsv" << 'PY'
import sys
maps = [[line.rstrip('\n').split('\t') for line in open(name) if not line.startswith('oldSuite') and line.strip()]
        for name in sys.argv[1:]]
for i, rows in enumerate(maps):
    for row in rows:
        for later in maps[i + 1:]:
            for old_suite, old_name, suite, name, why in (r[:5] for r in later if r[:2] == row[2:4]):
                row[2:5] = [suite, name, f'{row[4]}; {why}']
        print('\t'.join(row))
PY
  map=(--name-map "$out/name-map.tsv")
fi
python3 "$main/scripts/goport/compare-tests.py" "$base" "$out/results.json" "${map[@]}" --out "$out/compare.json" || rc=$?
((rc < 2)) || fail "compare-tests.py failed"
# The first message of each lost name, at most 12 names for each suite. A failed reference file has a failed test in
# another suite: goport-tests.sh gives it the status of its test, or of all go_baselines tests when it does not know
# the test. So those are only counted. The other lost reference files are not compared any more.
python3 - "$out" << 'PY'
import json, re, sys
from pathlib import Path
out = Path(sys.argv[1])
doc = json.loads((out / 'compare.json').read_text())
for line in doc['mapRejected']:
    print('map rejected:', line)
messages = {}
for tsv in out.glob('go_baselines_*.tsv'):
    for line in open(tsv, encoding='utf-8', errors='replace'):
        f = line.rstrip('\n').split('\t')
        if f[0] == 'fail' and len(f) > 3:
            messages[f'{f[1]} {f[2]}'] = f[3]
for suite, r in doc['suites'].items():
    names = [(k, n) for k in ('lost', 'absent', 'unrun') for n in r[k]]
    if not names:
        continue
    print(f'{suite}: ' + ', '.join(f'{len(r[k])} {k}' for k in ('lost', 'absent', 'unrun') if r[k]))
    if suite == 'go_baselines_reference':
        status = json.loads((out / 'results.json').read_text(errors='surrogateescape'))['suites'][suite]
        rest = [x for x in names if status.get(x[1]) != 'failed']
        print(f'  {len(names) - len(rest)} of them follow from the failed tests of the other suites')
        names = rest
    log = out / 'logs' / f'{suite}.log'
    text = log.read_text(errors='replace') if log.exists() else ''
    for kind, name in names[:12]:
        m = re.search(rf'^---- {re.escape(name)} stdout ----\n(.*?)(?=^---- |^failures:|\Z)', text, re.S | re.M)
        why = messages.get(name) or (m.group(1).strip().replace('\n', ' | ') if m else '')
        print(f'  {kind} {name}' + (f': {why[:600]}' if why else ''))
    if len(names) > 12:
        print(f'  and {len(names) - 12} more: {out}/compare.json')
PY
# Lost tests of go_baselines again, alone: this shows a failure that comes from the load. The verdict does not change.
if ((rc && ran)) && [[ $mode == fast && -s $boxes/$b ]]; then
  while read -r t; do
    got=$(box run "for i in 1 2 3; do timeout 60 cargo-fast test --release -p ts_goport --test go_baselines -- --exact $(printf %q "$t") \
      2>&1 | grep -q '^test result: ok. 1 passed' && echo ok || echo failed; done" < /dev/null | xargs) || got='no answer'
    echo "alone on the quiet box: $got ($t)"
  done < <(jq -r '.suites.go_baselines.lost[]' "$out/compare.json" | head -n 5)
fi
echo "$out"
exit $rc
}
