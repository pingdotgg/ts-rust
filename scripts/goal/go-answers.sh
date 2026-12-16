#!/usr/bin/env bash
# go-answers.sh: runs our own integration tests (crates/ts_goport/tests/*.rs) with the Go tsc in the place of our binary.
# So it shows for each test if its expected text is what Go does, and which tests have the answer of an older version.
#
# usage: scripts/goal/go-answers.sh <lane> [TEST_FILE...]
#   <lane>      a box of box.sh with a pushed tree. The first call builds the tests (2 to 4 minutes)
#   TEST_FILE   for example tsgo_stdio_end (default: each file that runs the binary, but effect_cases). go_baselines: only
#               its own tests that run the binary, and not the one that Go can block in (two parses that wait for each other)
#
# Each test runs with two versions of Go, the npm builds of the pins GO_OLD (default 3e9236361fa9) and GOPORT_PIN (default:
# `target` of UPSTREAM.json). Only the tests that fail with one of them are printed:
#   old answer   Go did this before and does not do it now. The test needs the answer of the new version
#   ours only    fails with both: a mode, a message or a mechanism that Go does not have (`--fast`, the launcher, a limit).
#                Such a test can also hold a text of Go. Then its log is worth a look
#   new answer   fails with the old version only. This is right after the step to the new version
# The logs are in /tmp/go-answers/<key>.<test file>.log on the box. A test that reads the output in a way that the Go
# binary cannot give (`pc=0x0` in the lines of a crash, no `--fast`) gets it from a small wrapper.
# After the run our binary is in its place again.
set -euo pipefail

if [[ ${1:-} == --on-box ]]; then # on the box, in the repo: --on-box OLD_KEY OLD_NPM NEW_KEY NEW_NPM [TEST_FILE...]
  old=$2 new=$4
  release=$PWD/target/goport-tests/release out=/tmp/go-answers
  mkdir -p "$out" "$HOME/goal/go-npm"
  for pair in "$2 $3" "$4 $5"; do
    read -r key npm <<< "$pair"
    dir=$HOME/goal/go-npm/$key
    [[ -d $dir ]] && continue
    mkdir "$dir.new"
    (cd "$dir.new" && npm pack --silent "@typescript/typescript-linux-x64@$npm" > /dev/null && tar xzf ./*.tgz --strip-components=1 && rm ./*.tgz)
    mv "$dir.new" "$dir"
  done
  shift 5
  files=("$@")
  if ((${#files[@]} == 0)); then
    mapfile -t files < <(grep -l CARGO_BIN_EXE_tsgo crates/ts_goport/tests/*.rs | xargs -n1 basename -s .rs | grep -v '^effect_cases$')
    files+=(go_baselines)
  fi
  targets=()
  for file in "${files[@]}"; do targets+=(--test "$file"); done
  cargo-fast test --release -p ts_goport "${targets[@]}" --no-run --message-format=json 2> "$out/build.log" |
    jq -r 'select(.reason == "compiler-artifact" and .profile.test and .executable) | "\(.target.name) \(.executable)"' > "$out/bins"
  # The binary of cargo stays as it was. Go's tsc needs its lib files in the folder of the binary.
  mv "$release/tsgo" "$release/tsgo.ours"
  trap 'rm -f "$release"/tsgo "$release"/lib*.d.ts; mv "$release/tsgo.ours" "$release/tsgo"' EXIT
  for key in "$old" "$new"; do
    go=$HOME/goal/go-npm/$key/lib
    rm -f "$release"/lib*.d.ts
    cp "$go"/lib*.d.ts "$release/"
    while read -r file bin; do
      rm -f "$release/tsgo"
      case $file in
        # These tests send signals or look at the process, so nothing can be between them and Go.
        tsgo_stdio_end | tsgo_watch_signal | tsgo_launch | tsgo_panic_hook | build_watch_parses) cp "$go/tsc" "$release/tsgo" ;;
        *)
          cat > "$release/tsgo" << EOF
#!/usr/bin/env bash
args=()
for arg in "\$@"; do [[ \$arg == --fast ]] || args+=("\$arg"); done
$go/tsc "\${args[@]}" 2> >(sed -u 's/ pc=0x[0-9a-f]*/ pc=0x0/' >&2)
EOF
          ;;
      esac
      chmod +x "$release/tsgo"
      only=()
      if [[ $file == go_baselines ]]; then
        only=(--skip default_mode_parses)
        while read -r path; do only+=("$(basename "$(dirname "$path")")::$(basename "$path" .rs)::"); done \
          < <(grep -rl CARGO_BIN_EXE_tsgo crates/ts_goport/tests/go_baselines)
      fi
      (cd crates/ts_goport && timeout -k 2 300 "$bin" --test-threads 8 "${only[@]}" > "$out/$key.$file.log" 2>&1) || true
    done < "$out/bins"
  done
  python3 - "$out" "$old" "$new" << 'EOF'
import re, sys
from pathlib import Path
out, old, new = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
def results(file):
    text = file.read_text(errors="replace")
    if not re.search("^test result: ", text, re.M):
        print(f"{file}: this run has no end, the tests that are not in it do not count")
    results = {name: word != "FAILED" for name, word in re.findall(r"^test (\S+)(?: - should panic)? \.\.\. ?(\w*)", text, re.M)}
    if "\nfailures:\n" in text:  # a line of a test can be mixed with its output, this list is not
        results |= dict.fromkeys(re.findall(r"^    (\S+)$", text[text.rfind("\nfailures:\n"):], re.M), False)
    return results
total = 0
for line in (out / "bins").read_text().split("\n")[:-1]:
    file = line.split(" ")[0]
    a, b = (results(out / f"{key}.{file}.log") for key in (old, new))
    total += len(b)
    for name in sorted(a.keys() | b.keys()):
        kind = {(True, False): "old answer", (False, False): "ours only", (False, True): "new answer"}.get((a.get(name), b.get(name)))
        if kind:
            print(f"{kind:12} {file}::{name}")
print(f"{total} tests with Go at {old} and {new}")
EOF
  exit
fi

self=$(realpath -- "${BASH_SOURCE[0]}")
tree=$(git -C "$(dirname "$self")" rev-parse --show-toplevel)
if [[ -z ${1:-} || $1 == -h || $1 == --help || $1 == help ]]; then
  sed -n '2,/^set -euo/p' "$self" | sed '$d; s/^# \{0,1\}//'
  exit 2
fi
lane=$1
shift
pin() { python3 "$tree/scripts/upstream/pin.py" show "$1" | jq -er '"\(.key) \(.npm)"'; }
# The tree of the lane can be older than this script, so the script goes to the box with the command.
exec "$tree/scripts/goal/box.sh" -l "$lane" run "echo $(base64 -w0 "$self") | base64 -d > /tmp/go-answers.sh &&
  bash /tmp/go-answers.sh --on-box $(pin "${GO_OLD:-3e9236361fa9}") $(pin "${GOPORT_PIN:-target}") $*"
