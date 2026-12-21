#!/usr/bin/env bash
# Builds the data of the Boat snapshot `<prefix>-lsp72` on an xlarge Boat box, from public sources only.
# usage (on the box): setup-box.sh all | next | <stage>...
#   all    on a fresh box, about 3 h 30 min. Before it: push the repo to /home/theo/Code/sandbox/ts-rust (`sudo mkdir -p
#          /home/theo && sudo chown $USER /home/theo`, then `boat push <id> <worktree> --to /home/theo/Code/sandbox/ts-rust`)
#   next   on a box from the snapshot of the last Go version, about 2 h 30 min. Before it: copy UPSTREAM.json, scripts/upstream,
#          scripts/goport and scripts/goal/lsp-api of the new version over those in /home/theo/Code/sandbox/ts-rust
# The Go version is the `target` of UPSTREAM.json there. Each stage can run again.
#   env        env.sh of the box: HOME=/home/theo, cargo, node 24
#   rust       toolchain 1.95.0
#   go         microsoft/TypeScript at the pin, and the two Go oracles:
#              embed  built from its tsc/, libs embedded (bundled:/// URIs), as a normal tsgo build
#              files  the linux-x64 tsc of npm, libs in files beside it, as the shipped tsc
#   repos      Query, Hono, Effect, ts-pattern and Zod at the pins of docs/project-inputs
#   node       node 24.13.0 and typescript 6.0.3 (the config reader of the prepare scripts)
#   npm        npm ci in the TypeScript checkout (np-suite)
#   inputs     the prepare-*-input(s) scripts, then project-inputs.sh lock
#   unpack     (next) the inputs from the images of the snapshot, in the place of repos, node and inputs
#   old        (next) saves the differences of main at the last version (known.py), then deletes its answers and runs
#   pin        box-only edit of UPSTREAM.json: the pin is `current` with this oracle's sha256 (Go puts absolute paths
#              in the binary, so its sha256 differs from the recorded one); links for the default oracle and Go paths
#   lsp        LSP traces: b1 and b2 (lsp-battery/ here), b4 and b5 (scripts/goport), fourslash (fourslash_import.py),
#              recover (recover_traces.py)
#   api        API traces: the 13 batteries of candidate.sh
#   known      (next) the old differences whose request is still in the traces: baseline/known.json
#   golden     answers of both Go oracles to every trace, then selfchecks (they mark the requests that Go varies on).
#              golden-embed and golden-files do one oracle
#   baseline   runs run.py baseline 2 times with the source build of Go. So each request that Go answers the same way
#              each time is protected. It replaces the old baseline of the box
#   baseline-files   the same for the npm binary of Go
#   baseline-ours    a build of ours in the place of Go: set OURS_TSC to the binary and OURS_COMMIT to its commit. The checks
#              then protect only what this build gets right, and compare every other answer with its answers
#   pack       makes the box small. Run it last, before `boat snapshot`: Boat restores a new box file by file, which
#              took 170 s before and 30 s after it. It moves the inputs (only */source: the runs use nothing else) and
#              the TypeScript checkout into images, which run.py unpacks on a new box (26 s for all), and deletes the
#              caches, the source repos of the inputs, and the raw answers of the base runs after the first (their hashes stay)
set -euo pipefail
[[ $# -gt 0 && $1 != help && $1 != -h && $1 != --help ]] || { sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0; }
# The stages delete folders that have the same paths on Theo's machines.
[[ -d /opt/ascii-agent ]] || { echo "setup-box.sh runs on a Boat box only" >&2; exit 2; }
H=/home/theo
R=$H/Code/sandbox/ts-rust
D=$H/lsp-api
read -r PIN COMMIT NPM < <(python3 "$R/scripts/upstream/pin.py" show target | jq -r '"\(.key) \(.commit) \(.npm)"')
export GOTOOLCHAIN=go1.27.4 CGO_ENABLED=0 GOAMD64=v1 # the Go that built the npm package
TS=$H/.explore/repos/microsoft__TypeScript@$PIN
ORACLE=$H/.local/bin/tsgo-oracle-$PIN
FILES=$D/files/lib # every binary that reads libs from files runs from here, so the lib URIs are equal
ROOT=$R/target/continuation-r97-goport
HERE=$R/scripts/goal/lsp-api
NODE=$H/node-v24.13.0-linux-x64/bin
API="qc qc-proto qc-callbacks qc-lsp tsp-lsp qc-xchecker hono hono-xchecker zod effect qc-ext hono-ext zod-ext"
LSP="b2-hono b4-hono b1-hono b4-zod b2-query-core fourslash-1 fourslash-2 fourslash-3 b4-utf8 b1-query-core b5-hono b5-effect b4-query-core b5-zod b1-inline b5-query-core b4-inline recover"
mkdir -p "$D/logs" "$H/.local/bin" "$H/.explore/repos"
[[ ! -f $D/env.sh ]] || . "$D/env.sh"

checkout() { # DIR URL COMMIT
  [[ $(git -C "$1" rev-parse HEAD 2>/dev/null) != "$3" ]] || return 0
  rm -rf "$1"
  git init -q "$1"
  git -C "$1" remote add origin "$2"
  git -C "$1" fetch -q --depth=1 --no-tags origin "$3"
  git -C "$1" -c advice.detachedHead=false checkout -q --detach "$3"
}

s_env() {
  cat > "$D/env.sh" <<'ENV'
export HOME=/home/theo LANG=C.UTF-8 CARGO_HOME=/usr/local/cargo RUSTUP_HOME=/usr/local/rustup
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
export PATH=/usr/local/cargo/bin:/home/theo/node-v24.13.0-linux-x64/bin:/usr/local/go/bin:/home/theo/.local/bin:/usr/local/bin:/usr/bin:/bin
ENV
  . "$D/env.sh"
}
s_rust() { rustup toolchain install 1.95.0 --profile minimal; }
s_go() {
  checkout "$TS" https://github.com/microsoft/TypeScript.git $COMMIT
  (cd "$TS/tsc" && go build -o "$ORACLE" ./cmd/tsc)
  "$ORACLE" --version
  local t
  t=$(mktemp -d)
  (cd "$t" && npm pack @typescript/typescript-linux-x64@$NPM --silent && tar -xzf ./*.tgz)
  rm -rf "$FILES"
  mkdir -p "$FILES"
  cp "$t"/package/lib/* "$FILES/"
  rm -rf "$t"
  "$FILES/tsc" --version
}
s_repos() {
  cd "$H/.explore/repos"
  checkout TanStack__query https://github.com/TanStack/query.git 44645e9eb1dafba5f2f229adb328582075484f36
  checkout honojs__hono https://github.com/honojs/hono.git 06880c4a2b04de9dd74217f26dd831209b9c01f1
  checkout Effect-TS__effect https://github.com/Effect-TS/effect.git 0d083ba26b2e1afec8d3e8d83db0d05683b6602b
  checkout gvergnaud__ts-pattern https://github.com/gvergnaud/ts-pattern.git c92ca435c7e1827e0fd55c539080ef1bfd6fe3f0
  checkout colinhacks__zod https://github.com/colinhacks/zod.git 43f729db4aa0cedff6d6b3261f33f8556b3c7102
}
s_node() {
  cd "$H"
  if [[ ! -x $NODE/node ]]; then
    curl -fsSLO https://nodejs.org/dist/v24.13.0/node-v24.13.0-linux-x64.tar.xz
    curl -fsSL https://nodejs.org/dist/v24.13.0/SHASUMS256.txt | grep ' node-v24.13.0-linux-x64.tar.xz$' | sha256sum -c -
    tar -xJf node-v24.13.0-linux-x64.tar.xz
    rm node-v24.13.0-linux-x64.tar.xz
  fi
  [[ -e /usr/bin/node ]] || sudo cp "$NODE/node" /usr/bin/node # prepare-query-inputs.mjs runs /usr/bin/node
  local t="$H/.bun/install/cache/typescript@6.0.3@@@1" tmp
  mkdir -p "$t"
  tmp=$(mktemp -d)
  (cd "$tmp" && npm pack typescript@6.0.3 --silent && tar -xzf typescript-6.0.3.tgz --strip-components=1 -C "$t")
  rm -rf "$tmp"
}
s_npm() { (cd "$TS" && npm ci --ignore-scripts --no-audit --no-fund --loglevel=error); }
s_inputs() {
  cd "$R"
  local i=$R/target/project-inputs t
  mkdir -p "$i"
  bash scripts/project-inputs.sh unlock > /dev/null 2>&1 || true
  env -u NODE_OPTIONS -u NODE_PATH /usr/bin/node scripts/prepare-query-inputs.mjs all > "$D/logs/in-query.log" 2>&1
  node scripts/prepare-hono-inputs.mjs "$H/.explore/repos/honojs__hono" "$i/hono" > "$D/logs/in-hono.log" 2>&1
  node scripts/prepare-effect-project-inputs.mjs > "$D/logs/in-effect.log" 2>&1
  # The script pins the npm package tree of the node install that made it. The npm 11.6.2 of the official node
  # 24.13.0 tarball has another tree hash. The input that it installs is the same (18 roots, 12,694 entries).
  t=scripts/prepare-ts-pattern-input.box.mjs
  sed "s/npmTree: '[0-9a-f]*'/npmTree: '2f1c344345184827b15ecf612d37c3e4613e876d7a059147f0d91496500cd73d'/" \
    scripts/prepare-ts-pattern-input.mjs > "$t"
  node "$t" "$i/ts-pattern" > "$D/logs/in-tsp.log" 2>&1
  mkdir -p "$i/zod/tmp"
  for a in materialize install audit; do
    systemd-run --user --scope --quiet --collect -p MemoryMax=2G -p MemorySwapMax=0 \
      env ZOD_INPUT_OUT="$i/zod" NODE_OPTIONS=--max-old-space-size=768 TMPDIR="$i/zod/tmp" \
      "$NODE/node" scripts/prepare-zod-project-input.mjs $a >> "$D/logs/in-zod.log" 2>&1
  done
  bash scripts/project-inputs.sh lock
}
s_unpack() {
  local n
  for n in query hono effect zod ts-pattern; do
    [[ -z $(ls -A "$R/target/project-inputs/$n/source" 2> /dev/null) ]] || continue
    mkdir -p "$R/target/project-inputs/$n"
    unsquashfs -quiet -no-progress -force -dest "$R/target/project-inputs/$n/source" "$D/images/$n.sqfs"
  done
}
s_old() {
  [[ -f $D/old-known.json.gz ]] || python3 "$HERE/known.py" save
  rm -rf "$D/runs" "$D/baseline" "$D/bins" "$ROOT/compat-backlog/np-suite" "$ROOT/ls-oracle/battery"/{golden,results} "$ROOT/tests2/api"/{golden,results}
  mkdir -p "$D"/{runs,baseline,bins}
}
s_known() { python3 "$HERE/known.py" match; }
s_pin() {
  python3 - "$R/UPSTREAM.json" $PIN "$ORACLE" <<'PY'
import hashlib, json, sys
path, key, oracle = sys.argv[1:]
c = json.load(open(path))
c["pins"][key]["oracle"]["sha256"] = hashlib.sha256(open(oracle, "rb").read()).hexdigest()
c["current"] = key
open(path, "w").write(json.dumps(c, indent=2) + "\n")
PY
  ln -sfn "$ORACLE" "$H/.local/bin/tsgo-oracle"
  ln -sfn "$TS/tsc" "$H/.explore/repos/microsoft__typescript-go"
}
s_lsp() {
  local g=$R/target/goal-lsp/gen t=$ROOT/ls-oracle/battery/traces rec=$D/fourslash-rec
  rm -rf "$g" "$rec" "$t"
  mkdir -p "$g" "$t"
  cp "$R"/scripts/goport/lsp_battery*.py "$g/"
  cp -r "$HERE/lsp-battery" "$g/"
  python3 - "$g/lsp-battery" <<'PY'
import os, re, sys
root = sys.argv[1]
parts = re.split(r"^-- (\S+) --\n", open(f"{root}/inline-cases.txt", encoding="utf-8").read(), flags=re.M)
for name, body in zip(parts[1::2], parts[2::2]):
    path = f"{root}/inline/{name}"
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(body.replace("\n", "\r\n") if name == "unicode/names.ts" else body)
PY
  for b in b1 b2; do python3 "$g/lsp_battery.py" build --battery $b --out "$ROOT/ls-oracle/battery"; done
  python3 "$g/lsp_battery_edits.py" build --out "$t"
  python3 "$g/lsp_battery_fixes.py" build --out "$t"
  python3 "$HERE/fourslash_import.py" record --go "$TS/tsc" --out "$rec" --jobs 12
  python3 "$HERE/fourslash_import.py" convert --rec "$rec" --out "$t/fourslash"
  python3 "$HERE/recover_traces.py" "$t"
}
api_build() { python3 "$R/scripts/goport/api_oracle.py" build --battery "$1" --preset "$2" --kind "$3" --oracle "$ORACLE" --force; }
s_api() {
  cd "$R"
  api_build qc query-core files
  api_build qc-proto query-core proto
  api_build qc-callbacks query-core callbacks
  api_build qc-lsp query-core lsp
  api_build qc-xchecker query-core xchecker
  api_build qc-ext query-core ext
  api_build hono hono files
  api_build hono-xchecker hono xchecker
  api_build hono-ext hono ext
  api_build zod zod files
  api_build zod-ext zod ext
  api_build effect effect files
  api_build tsp-lsp ts-pattern lsp
}
# step KIND STEP BATTERY GO [args]: one step of lsp_oracle.py or api_oracle.py for one battery.
step() {
  local out=$ROOT/ls-oracle/battery
  [[ $1 == lsp ]] || out=$ROOT/tests2/api
  python3 scripts/goport/"$1"_oracle.py "$2" --out-root "$out" --battery "$3" --oracle "$4" --jobs 6 "${@:5}" \
    > "$D/logs/$2-$1-$3-$(basename "$4").log" 2>&1 || { echo "$2 $1 $3 failed (log in $D/logs)"; return 255; }
}
# Each tool is one Python process, so 5 batteries run at a time. With more, some Go answers take over 60 s.
# LSP needs 8 selfcheck runs: Go gives another answer to some completions in about 1 of 5 runs.
go_answers() {
  cd "$R"
  export -f step
  export ROOT D GO_BIN=$1
  printf 'lsp %s\n' $LSP | cat - <(printf 'api %s\n' $API) | xargs -P 5 -L 1 bash -c 'step $0 record $1 "$GO_BIN"'
  printf 'lsp %s 8\n' $LSP | cat - <(printf 'api %s 3\n' $API) | xargs -P 5 -L 1 bash -c 'step $0 selfcheck $1 "$GO_BIN" --runs $2'
}
s_golden-embed() { go_answers "$ORACLE"; }
s_golden-files() { go_answers "$FILES/tsc"; }
s_golden() { s_golden-embed && s_golden-files; }
# baseline_runs BIN LABEL NAME COMMIT: replaces the baseline of this kind of binary with 2 runs of BIN.
baseline_runs() {
  local n l
  for n in 1 2 3; do
    l=$2$n
    rm -rf "$D/runs/$l" "$ROOT/ls-oracle/battery/results/$l" "$ROOT/tests2/api/results/$l" "$ROOT/compat-backlog/np-suite/$l"
  done
  mkdir -p "$D/baseline"
  python3 "$HERE/run.py" baseline --bin "$1" --label "${2}1" --name "$3" --commit "$4" --new
  python3 "$HERE/run.py" baseline --bin "$1" --label "${2}2" --name "$3" --commit "$4"
  rm -f "$FILES/cand-$2"*
}
s_baseline() { baseline_runs "$ORACLE" go-r Go "$COMMIT"; }
s_baseline-files() { baseline_runs "$FILES/tsc" go-files-r Go "$COMMIT"; }
s_baseline-ours() {
  : "${OURS_TSC:?set OURS_TSC to a build of ours}" "${OURS_COMMIT:?set OURS_COMMIT to its commit}"
  baseline_runs "$OURS_TSC" ours-r ours "$OURS_COMMIT"
}
s_pack() {
  local i=$R/target/project-inputs m=$D/images n
  for n in "$i"/{query,hono,effect,zod,ts-pattern}/source "$TS"; do
    [[ -n $(ls -A "$n" 2> /dev/null) ]] || { echo "pack: $n is empty. Do a full run on this box first: it unpacks the images" >&2; exit 2; }
  done
  rm -rf "$m"
  mkdir -p "$m"
  for n in query hono effect zod ts-pattern; do mksquashfs "$i/$n/source" "$m/$n.sqfs" -quiet -no-progress; done
  mksquashfs "$TS" "$m/typescript.sqfs" -quiet -no-progress
  chmod -R u+w "$i"
  [[ ! -d $H/go ]] || chmod -R u+w "$H/go"
  rm -rf "$i" "$TS" "$H/go" "$H/.cache" "$H/.npm" "$H/.bun" "$D/fourslash-rec" \
    "$H/.explore/repos"/{TanStack__query,honojs__hono,Effect-TS__effect,gvergnaud__ts-pattern,colinhacks__zod} \
    "$ROOT/ls-oracle/battery/results"/*-r[23]/responses "$ROOT/tests2/api/results"/*-r[23]/responses
  mkdir -p "$i" "$TS"
  ls -la "$m"
}

ALL=(env rust go repos node npm inputs pin lsp api golden baseline baseline-files pack)
NEXT=(unpack go npm old pin lsp api known golden baseline baseline-files pack)
case $1 in all) set -- "${ALL[@]}" ;; next) set -- "${NEXT[@]}" ;; esac
for s in "$@"; do
  declare -F "s_$s" > /dev/null || { echo "unknown stage $s" >&2; exit 2; }
  t=$SECONDS
  echo "== $s"
  "s_$s"
  echo "== $s done in $((SECONDS - t))s"
done
