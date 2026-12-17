#!/usr/bin/env bash
# box.sh: one Boat build box per lane (16 vCPU, 32 GB) with this repo and a warm incremental target dir.
#
# usage: scripts/goal/box.sh [-l LANE] <command> [args]
#   new <lane> [snapshot]    make the box (default snapshot: <prefix>-test72) and save its id in target/goal/boxes/<lane>.
#                            It takes the fastest of up to 5 hosts. It lives 4 hours (BOX_TTL=<seconds>, or `extend`)
#   push [<lane>] [<tree>]   copy the worktree to the box. Only changed files are written, so builds stay incremental.
#                            <tree>: default the tree of the last push, else target/wt/<lane>, else the tree of the cwd
#   check [cargo args]       cargo check -p ts_goport. `check --workspace --all-targets` also checks the tests
#   build [cargo args]       release build of tsgo (or --bins, ...), then the path of the binary on the box
#   run <command...>         a bash command in the repo dir of the box. Keeps stdout, stderr and the exit code
#   get <remote> <local>     copy a file or a dir from the box. A relative <remote> starts at the repo dir
#   put <local> <remote>     copy a file or a dir to the box
#   job <name> <command...>  as run, detached: for a command that takes more than 10 minutes
#   wait <name>              wait for a job (at most 9 minutes), print the end of its log, exit with its code.
#                            Exit 75: it still runs, call wait again. Exit 137: it was killed (or the box restarted)
#   extend <hours>           set the remaining life of the box
#   list                     the lanes, their boxes and trees
#   delete <lane>            delete the box
#   snapshot build|test      make the snapshot <prefix>-build (from public sources and `main`) or <prefix>-test72 (from
#                            <prefix>-build, public sources and the tree of this script) again
#                            (5 and 12 minutes: run it in the background)
# LANE: -l, else BOX_LANE, else the lane whose tree is the tree of the cwd.
#
# The Go version is the `target` of UPSTREAM.json, or GOPORT_PIN=<key>: GOPORT_PIN=3e9236361fa9 is TypeScript 7.1.0-beta
# with the snapshot <prefix>-test. Every command on the box gets it as GOPORT_PIN and TS_GO_REPO.
#
# <prefix> is the text of target/goal/boxes/prefix, or `ts-rust` without this file. The other scripts here use it too.
#
# example: box.sh new types && box.sh push types && box.sh -l types check && box.sh -l types build
#
# On the box: the repo is /home/theo/Code/sandbox/ts-rust (UPSTREAM.json and the goport tools need that path).
# check and build use /home/theo/goal/cargo-fast: see its comment below for the settings. Call it in `run` for
# another cargo command with the same warm target: box.sh run cargo-fast test --release -p ts_goport --test emit_pool
# The fast tsgo gives the same output as a release build. Do not time it and do not measure its size.
set -euo pipefail

self=$(realpath -- "${BASH_SOURCE[0]}")
tree=$(git -C "$(dirname "$self")" rev-parse --show-toplevel)
main=$(dirname "$(git -C "$tree" rev-parse --path-format=absolute --git-common-dir)")
boxes=$main/target/goal/boxes
prefix=$(cat "$boxes/prefix" 2>/dev/null || echo ts-rust)
repo=/home/theo/Code/sandbox/ts-rust
export PATH="$HOME/.local/bin:$HOME/.ascii/bin:$PATH" BOAT_NO_UPDATE=1

fail() { echo "box.sh: $*" >&2; exit 2; }
pin=$(python3 "$tree/scripts/upstream/pin.py" show "${GOPORT_PIN:-target}" | jq -er 'select(.boat != null)') || fail "no snapshots for this Go version"
test_snapshot=$prefix-test$(jq -r .boat <<< "$pin")
pin_env=$(jq -r '"export GOPORT_PIN=\(.key) TS_GO_REPO=\(.goCheckout)"' <<< "$pin")
usage() { sed -n '2,/^set -euo/p' "$self" | sed '$d; s/^# \{0,1\}//'; }

# ---- files of the snapshots -----------------------------------------------------------------------------------

# The environment of every command: zbook's HOME, the box toolchains, a user systemd bus (goport-tests.sh and
# run-cargo-capped.sh use systemd-run --user), a jemalloc that does not depend on the address bits of the host, and
# the Go pin for a test that runs outside goport-tests.sh.
env_sh() { cat << EOF
export HOME=/home/theo USER=user LANG=C.UTF-8 CARGO_HOME=/usr/local/cargo RUSTUP_HOME=/usr/local/rustup
export PATH=/home/theo/goal:/home/theo/.local/bin:/home/user/.nvm/versions/node/v24.22.1/bin:/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
export XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus
export JEMALLOC_SYS_WITH_LG_VADDR=48 CARGO_TERM_COLOR=never CARGO_TERM_PROGRESS_WHEN=never PYTHONDONTWRITEBYTECODE=1
export TS_CARGO_JOBS=16 TS_CARGO_SLOTS=1 TS_CARGO_SCCACHE=0
$pin_env
export COMPILER_RUNNER_TMP=/tmp/compiler-runner
EOF
}

# Cargo for edits. A change of these settings needs new snapshots, because the warm target is built with them.
# Release tsgo after a one-line checker edit, 16 vCPU Zen 5: 43 s with run-cargo-capped.sh, 22 s with this.
cargo_fast() { cat << 'EOF'
#!/usr/bin/env bash
# cargo-fast <cargo args>: cargo with the edit-loop settings of scripts/goal/box.sh.
# - nightly with a parallel frontend, and incremental ts_goport and parts
# - no thin-local LTO between the codegen units of a crate: half of the time of a checker edit
# - 512 codegen units, no debug info, huge pages for rustc
unset RUSTUP_TOOLCHAIN CARGO_INCREMENTAL
export RUSTFLAGS=-Zthreads=16 CARGO_BUILD_JOBS=16
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-/home/theo/Code/sandbox/ts-rust/target/goport-tests}
export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=512
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_CODEGEN_UNITS=256
export MALLOC_CONF=thp:always,metadata_thp:always,dirty_decay_ms:-1,muzzy_decay_ms:-1
inc=()
for c in ts_goport goport_core goport_util goport_lsproto; do inc+=(--config "profile.release.package.$c.incremental=true"); done
exec cargo +nightly "${inc[@]}" "$@"
EOF
}

# ---- box access ----------------------------------------------------------------------------------------------

need_lane() {
  if [[ -z $lane ]]; then
    local top hits
    top=$(git rev-parse --show-toplevel 2> /dev/null) || top=-
    mapfile -t hits < <(grep -lxF -- "$top" "$boxes"/*.tree 2> /dev/null)
    ((${#hits[@]} == 1)) || fail "which lane? ${#hits[@]} lanes have the tree $top. Use -l LANE"
    lane=$(basename "${hits[0]}" .tree)
  fi
  [[ -s $boxes/$lane ]] || fail "lane $lane has no box: box.sh new $lane"
  id=$(< "$boxes/$lane")
}

# on COMMAND: a bash command in the repo dir of the box $id.
on() {
  local rc=0
  boat exec "$id" --timeout 0 --stream --json -- "bash -c $(printf %q ". /home/theo/env.sh && $pin_env && cd $repo && $1")" |
    jq -rj --unbuffered 'if .type == "stdout" then .data elif .type == "stderr" then (.data | stderr | empty)
      elif .type == "exit" or .type == "attached" then empty else (tojson + "\n" | stderr | empty) end' || rc=${PIPESTATUS[0]}
  return "$rc"
}

# job_killed J: a test for `on`: job J has no process and no exit code, so it was killed or the box restarted
job_killed() { echo "[[ ! -e $1.rc && -e $1.pid ]] && ! kill -0 \$(< $1.pid) 2> /dev/null"; }

# probe ID: the time of a fixed loop on all cores at once (median, ms), and the CPU. A quiet Zen 5 host (family 26)
# has about 350, a Zen 4c host (family 25) 1000. Neighbors on the host make it slower: up to 2 times.
probe() {
  boat exec "$1" --timeout 60 -- 'python3 -c "
import multiprocessing, re, time
def loop(_):
    t, x = time.perf_counter(), 0
    for i in range(6_000_000): x = (x * 31 + i) & 0xffffffff
    return int((time.perf_counter() - t) * 1000)
with multiprocessing.Pool() as pool: ms = sorted(pool.map(loop, range(multiprocessing.cpu_count()), 1))
cpu = dict(re.findall(r\"^(cpu family|model|cpu MHz)\\s*: (\\S+)\", open(\"/proc/cpuinfo\").read(), re.M))
print(ms[len(ms) // 2], \"ms, cpu family\", cpu[\"cpu family\"], \"model\", cpu[\"model\"], cpu[\"cpu MHz\"], \"MHz\")"' | jq -r .stdout
}

drop() { local x; for x in $id $new; do boat delete "$x" --yes > /dev/null; done; }

# create NAME SNAPSHOT: a box on a fast host: the first with a probe under 450 ms, else the best of 5. Sets id.
# The box is deleted when this script ends, unless the caller clears the trap.
create() {
  local try speed best=''
  id='' new=''
  trap drop EXIT
  for try in 1 2 3 4 5; do
    new=$(boat new --name "$prefix-$1" --type xlarge --from "$2" --ttl "${BOX_TTL:-14400}" --json | jq -r 'select(.event == "ready").id')
    [[ $new == bx_* ]] || fail "boat new --from $2 gave no box"
    speed=$(probe "$new")
    echo "$1, try $try: $new, ${speed:=9999 ms, no answer}" >&2
    if [[ -z $best ]] || ((${speed%% *} < ${best%% *})); then
      [[ -z $best ]] || boat delete "$id" --yes > /dev/null
      id=$new best=$speed
    else
      boat delete "$new" --yes > /dev/null
    fi
    ((${best%% *} > 450)) || break
  done
  # Boat starts the box with FUSE mounts on /home/theo and /usr, fills the disk (30 to 70 s) and then swaps the
  # mounts. A process from before the swap keeps a working directory that does not exist (goport-tests.sh failed).
  # Boat also takes back each free 2 MB block of the guest after some seconds (free page reporting), and the next use
  # of it faults in the host: a check after a pause took 12 s, and 8 s without the balloon driver.
  boat exec "$id" --timeout 600 -- 'cd /; until [[ -e /var/lib/ascii-lazy/hydration-done || ! -d /var/lib/ascii-lazy ]] && ! grep -qE " (/home/theo|/home|/usr|/etc) fuse" /proc/mounts; do sleep 1; done
    for d in /sys/bus/virtio/drivers/virtio_balloon/virtio*; do basename "$d" | sudo tee /sys/bus/virtio/drivers/virtio_balloon/unbind; done; true' > /dev/null || fail "$id: the restore of $2 did not end"
  echo "$1: $id" >&2
}

tree_of() {
  if [[ -n ${1:-} ]]; then git -C "$1" rev-parse --show-toplevel
  elif [[ -s $boxes/$lane.tree ]]; then cat "$boxes/$lane.tree"
  elif [[ -d $main/target/wt/$lane ]]; then echo "$main/target/wt/$lane"
  else git rev-parse --show-toplevel; fi
}

# copy_tree TREE: the files of a worktree to the repo of the box $id. It prints the number of the changed files.
copy_tree() {
  local log
  log=$(mktemp)
  # -c without -t: an unchanged file keeps its time, and a changed file gets the time of the push. So cargo sees
  # each change and nothing else.
  rsync -rlpcz --delete --filter=':- .gitignore' --exclude=/target --exclude=/.git -e "$self _ssh" \
    --out-format='%o %n' "$1/" "$id:$repo/" > "$log" || { rm -f "$log"; fail "push failed"; }
  grep -vc '/$' "$log" || true
  rm -f "$log"
}

push() {
  local tree changed
  tree=$(tree_of "${1:-}")
  [[ -f $tree/crates/ts_goport/Cargo.toml ]] || fail "$tree is not a tree of this repo"
  echo "$tree" > "$boxes/$lane.tree"
  changed=$(copy_tree "$tree")
  echo "pushed $tree ($(git -C "$tree" rev-parse --short HEAD)) to $lane: $changed files changed on the box" >&2
}

# ---- snapshots -----------------------------------------------------------------------------------------------

# <prefix>-build, on a box from `rust-dev`: packages, toolchains and binaryen.
provision_build() { cat << 'EOF'
set -euo pipefail
sudo install -d -o user -g user /home/theo
mkdir -p /home/theo/{goal,jobs,tools,.local/bin,.explore/repos,Code/sandbox}
export DEBIAN_FRONTEND=noninteractive NEEDRESTART_SUSPEND=1 CARGO_HOME=/usr/local/cargo RUSTUP_HOME=/usr/local/rustup PATH=/usr/local/cargo/bin:$PATH
sudo -E apt-get -f install -yq > /dev/null
sudo apt-get update -qq
sudo -E apt-get install -yq musl-tools jq brotli zstd python3-psutil bubblewrap mold lld clang > /dev/null
# The perf of the image, also on a host with another kernel (the wrapper /usr/bin/perf refuses that).
sudo ln -sf "$(ls /usr/lib/linux-tools/*/perf | tail -1)" /usr/local/bin/perf
for t in 1.95.0 1.98.1 1.100.1 nightly; do
  rustup toolchain install $t --profile minimal -c rust-src,rustfmt,llvm-tools -c clippy \
    -t x86_64-unknown-linux-musl,wasm32-wasip1 2>&1 | grep -E 'installed|error' || true
done
# The nightly of run-cargo-capped.sh.
rustup toolchain install nightly-2026-06-17 --profile minimal 2>&1 | grep -E 'installed|error' || true
cargo install cargo-bloat twiggy cargo-llvm-lines --locked 2>&1 | tail -1
b=binaryen-version_134.a
curl -fsSL "https://github.com/WebAssembly/binaryen/releases/download/${b#binaryen-}/$b-x86_64-linux.tar.gz" | tar -xzC /home/theo/tools
sudo ln -sf /home/theo/tools/$b/bin/wasm-{opt,dis} /usr/local/bin/
wasm-opt --version
EOF
}

# $test_snapshot, on a box from <prefix>-build: what goport-tests.sh needs, from public sources.
provision_test() { cat << 'EOF'
set -euo pipefail
. /home/theo/env.sh
pin=$(python3 scripts/upstream/pin.py show)
commit=$(jq -r .commit <<< "$pin") go=$(jq -r .goCheckout <<< "$pin") oracle=$(jq -r .oracle.path <<< "$pin") sha=$(jq -r .oracle.sha256 <<< "$pin")
gover=$(jq -r .oracle.go <<< "$pin")
ts=${go%/tsc}
git init -q "$ts"
git -C "$ts" fetch -q --depth=1 --no-tags https://github.com/microsoft/TypeScript.git "$commit"
git -C "$ts" checkout -q --detach FETCH_HEAD
(cd "$ts" && npm ci --ignore-scripts --no-audit --no-fund --loglevel=error --no-update-notifier)
# pin.py checks the sha256 of the oracle. Go puts the paths of its own dir and of the source in the binary, so this
# Go dir and $ts, with the options of UPSTREAM.json, give the recorded bytes.
curl -fsSL "https://go.dev/dl/$gover.linux-amd64.tar.gz" | tar -xzC /home/theo/.local
ln -sfn ../go/bin/go /home/theo/.local/bin/go
(cd "$go" && GOTOOLCHAIN=$gover CGO_ENABLED=0 GOAMD64=v1 go build -o "$oracle" ./cmd/tsc)
echo "$sha  $oracle" | sha256sum -c
rm -rf /home/theo/.cache
EOF
}

# script NAME DIR: runs the script of stdin on the box $id in DIR.
script() {
  echo "== $1 ($(date +%T))" >&2
  boat ssh "$id" -- "cat > /tmp/$1.sh"
  repo=$2 on "bash /tmp/$1.sh"
}

snapshot() {
  local tmp
  [[ $1 == build || $1 == test ]] || fail "snapshot build or snapshot test"
  BOX_TTL=7200 create "snapshot-$1" "$([[ $1 == build ]] && echo rust-dev || echo "$prefix-build")"
  if [[ $1 == build ]]; then
    boat ssh "$id" -- 'sudo install -d -o user -g user /home/theo && touch /home/theo/env.sh'
    provision_build | script packages /
    env_sh | boat ssh "$id" -- 'cat > /home/theo/env.sh'
    cargo_fast | boat ssh "$id" -- 'cat > /home/theo/goal/cargo-fast && chmod +x /home/theo/goal/cargo-fast'
    tmp=$(mktemp)
    git -C "$main" bundle create -q "$tmp" main
    boat scp "$tmp" "$id:/home/theo/main.bundle" > /dev/null
    rm "$tmp"
    script repo / << EOF
set -e
git clone -q -b main /home/theo/main.bundle $repo && rm /home/theo/main.bundle
git -C $repo remote remove origin
cd $repo && cargo fetch --locked
EOF
    # A push rewrites only files that differ from the sources that the target was built from.
    on 'set -e; cargo-fast check -p ts_goport; cargo-fast check --workspace --all-targets; cargo-fast build --release -p ts_goport --bins'
  else
    # The tree of this script has the pin in its UPSTREAM.json, and its sources give a warm target for the lanes.
    copy_tree "$tree" > /dev/null
    env_sh | boat ssh "$id" -- 'cat > /home/theo/env.sh'
    on 'git add -A && git -c user.name=box -c user.email=box@box commit -q --allow-empty -m "the tree of the snapshot"'
    provision_test | script data "$repo"
    boat scp "$(dirname "$self")/goport-tests.sh" "$id:/home/theo/goal/goport-tests.sh" > /dev/null
    # The first builds of the test binaries: the fast one, then the one of build-goport-tests.sh.
    on 'set -e; bash /home/theo/goal/goport-tests.sh _build fast /home/theo/warm1
      bash /home/theo/goal/goport-tests.sh _build evidence /home/theo/warm2; rm -r /home/theo/warm1 /home/theo/warm2'
  fi
  # A restore rounds the times of directories down to seconds. Cargo then sees a dependency that is newer than its
  # user and builds again. With one time for all of target nothing is newer.
  on 'find target -exec touch -hd "@$(date +%s)" {} +; sync; du -sh target; df -h / | tail -1'
  boat snapshot "$id" "$([[ $1 == build ]] && echo "$prefix-build" || echo "$test_snapshot")" --json | tail -1
}

# ---- commands -------------------------------------------------------------------------------------------------

lane=${BOX_LANE:-}
if [[ ${1:-} == -l ]]; then lane=${2:?-l needs a lane}; shift 2; fi
cmd=${1:-help}
shift || true
mkdir -p "$boxes"

# One brace group with an exit: an edit of this file does not change a running copy.
{
case $cmd in
  help | -h | --help) usage ;;
  _ssh) boat ssh "$1" -- "${*:2}" ;; # rsync -e
  new)
    lane=${1:-$lane}
    [[ $lane =~ ^[A-Za-z0-9][A-Za-z0-9._-]*$ && $lane != *.tree ]] || fail "new <lane>: letters, digits, dot, dash"
    [[ ! -e $boxes/$lane ]] || fail "lane $lane has the box $(< "$boxes/$lane"): box.sh delete $lane first"
    create "$lane" "${2:-$test_snapshot}"
    echo "$id" > "$boxes/$lane"
    trap - EXIT
    ;;
  push)
    lane=${1:-$lane}
    need_lane
    push "${2:-}"
    ;;
  check)
    need_lane
    [[ " $* " =~ \ (-p|--package|--workspace)[\ =] ]] || set -- -p ts_goport "$@"
    on "cargo-fast check $(printf '%q ' "$@")"
    ;;
  build)
    need_lane
    [[ " $* " =~ \ (-p|--package|--workspace)[\ =] ]] || set -- -p ts_goport "$@"
    [[ " $* " =~ \ --(bin|bins|lib|example|test)[\ =] ]] || set -- "$@" --bin tsgo
    on "cargo-fast build --release $(printf '%q ' "$@")"
    echo "$repo/target/goport-tests/release/tsgo"
    ;;
  run) need_lane; on "$*" ;;
  get)
    need_lane
    (($# == 2)) || fail "get <remote> <local>"
    [[ $1 == /* ]] || set -- "$repo/$1" "$2"
    rsync -az -e "$self _ssh" "$id:$1" "$2"
    ;;
  put)
    need_lane
    (($# == 2)) || fail "put <local> <remote>"
    [[ $2 == /* ]] || set -- "$1" "$repo/$2"
    rsync -az -e "$self _ssh" "$1" "$id:$2"
    ;;
  job)
    need_lane
    [[ ${1:-} =~ ^[A-Za-z0-9._-]+$ && $# -ge 2 ]] || fail "job <name> <command...>"
    j=/home/theo/jobs/$1
    on "[[ ! -e $j.log || -e $j.rc ]] || { $(job_killed "$j"); } || { echo 'job $1 still runs' >&2; exit 2; }
      rm -f $j.rc $j.pid; setsid nohup bash -c $(printf %q "echo \$\$ > $j.pid; (${*:2}); echo \$? > $j.rc") > $j.log 2>&1 < /dev/null & echo started $1"
    ;;
  wait)
    need_lane
    j=/home/theo/jobs/${1:?wait <name>}
    on "[[ -e $j.log ]] || { echo 'no job $1' >&2; exit 2; }
      until [[ -e $j.rc ]] || { $(job_killed "$j"); } || ((SECONDS > 530)); do sleep 2; done; tail -n 30 $j.log
      [[ -e $j.rc ]] || { $(job_killed "$j") && echo 'job $1 was killed: it has no exit code' >&2 && exit 137; } || exit 75
      exit \$(cat $j.rc)"
    ;;
  extend) need_lane; boat extend "$id" --hours "${1:?extend <hours>}" > /dev/null && echo "$lane: $1 hours from now" ;;
  list)
    states=$(boat list --json | jq -r '.sandboxes[] | "\(.id) \(.state) until \(.archiveAfter)"')
    for f in "$boxes"/*; do
      [[ -f $f && $f != *.tree ]] || continue
      echo "$(basename "$f") $(grep -F "$(< "$f")" <<< "$states" || echo "$(< "$f") gone") $(cat "$f.tree" 2> /dev/null || true)"
    done
    ;;
  delete)
    lane=${1:-$lane}
    need_lane
    boat delete "$id" --yes > /dev/null || fail "boat delete $id failed"
    rm -f "$boxes/$lane" "$boxes/$lane.tree"
    echo "deleted $id ($lane)"
    ;;
  snapshot) snapshot "${1:-}" ;;
  *) fail "unknown command $cmd (box.sh help)" ;;
esac
exit
}
