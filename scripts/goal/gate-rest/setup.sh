#!/usr/bin/env bash
# setup.sh: makes the data of the Boat snapshot `goal-gate` in ~/gate, on a box from the snapshot `goal-lsp`.
# usage (on the box, with HOME=/home/theo, from the uploaded folder ~/gate/gate-rest): bash setup.sh [stage...]
# All of it comes from public sources. `gate-rest.sh --new-snapshot` does the whole work: about 11 minutes.
#   env      env.sh: node 24.13.0 and Go in the PATH
#   go       go/embed/tsc: Go's tsc with embedded lib files. go/files: tsc and lib files of npm typescript@7.1.0-beta
#   dump     typesymdump: a small Go program, built inside of the Go source at the pin (typesymdump.go)
#   ts       typescript 6.0.3 and 7.0.2 of npm: they write the build info of another version
#   repos    img/*.sqfs: Query, Hono, Effect, Zod and ts-pattern with their packages, from the images of goal-lsp
#            (scripts/goal/lsp-api/setup-box.sh clones them at the commits of docs/project-inputs), and typescript-eslint
#   golden   golden/*.tgz: the types and symbols that Go gives (stage typesyms), 3 runs for each project and mode
#   clean    deletes everything else of the box. Run it last, before `boat snapshot`
set -euo pipefail
[[ -d /opt/ascii-agent ]] || { echo "setup.sh runs on a Boat box only" >&2; exit 2; }
G=$HOME/gate
TS=$G/make/typescript/tsc # the Go source at the pin
ESLINT=d97e372439b0998590dbc06e499e5f44deeb3a04 # typescript-eslint v8.76.0
mkdir -p "$G"/{img,make,ts,go/embed,tmp}
[[ ! -f $G/env.sh ]] || . "$G/env.sh"

s_env() {
  cat > "$G/env.sh" <<'ENV'
export HOME=/home/theo LANG=C.UTF-8 PYTHONDONTWRITEBYTECODE=1
export PATH=/home/theo/node-v24.13.0-linux-x64/bin:/usr/local/go/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin
ENV
  . "$G/env.sh"
}
s_go() {
  cp "$HOME/.local/bin/tsgo-oracle-3e9236361fa9" "$G/go/embed/tsc"
  rm -rf "$G/go/files"
  cp -r "$HOME/lsp-api/files/lib" "$G/go/files"
  find "$G/go/files" -maxdepth 1 -type f ! -name 'lib*.d.ts' ! -name tsc -delete
  "$G/go/embed/tsc" --version
  "$G/go/files/tsc" --version
}
s_dump() {
  local here=$G/gate-rest
  [[ -d $TS ]] || unsquashfs -no-progress -quiet -d "$G/make/typescript" "$HOME/lsp-api/images/typescript.sqfs" > /dev/null
  jq -n --arg ts "$TS" --arg here "$here" '{Replace: {($ts + "/cmd/typesymdump/main.go"): ($here + "/typesymdump.go"),
    ($ts + "/internal/testutil/tsbaseline/export.go"): ($here + "/tsbaseline_export.go")}}' > "$G/make/overlay.json"
  (cd "$TS" && GOTOOLCHAIN=go1.27.1 CGO_ENABLED=0 GOAMD64=v1 go build -overlay "$G/make/overlay.json" -o "$G/typesymdump" ./cmd/typesymdump)
}
s_ts() {
  local spec dir
  for spec in typescript@6.0.3 @typescript/typescript-linux-x64@7.0.2; do
    dir=$G/ts/${spec##*@}
    rm -rf "$dir" && mkdir -p "$dir"
    (cd "$dir" && npm pack "$spec" --silent > /dev/null && tar -xzf ./*.tgz && rm ./*.tgz)
  done
}
pack() { # NAME DIR: an image where each folder has write permission: a copy-on-write layer keeps the permissions
  chmod -R u+w "$2"
  rm -f "$G/img/$1.sqfs"
  mksquashfs "$2" "$G/img/$1.sqfs" -quiet -no-progress -comp zstd -Xcompression-level 6
}
s_repos() {
  local n dir=$G/make/typescript-eslint
  for n in query hono effect zod ts-pattern; do
    rm -rf "$G/make/$n"
    unsquashfs -no-progress -quiet -d "$G/make/$n" "$HOME/lsp-api/images/$n.sqfs" > /dev/null
    chmod -R u+w "$G/make/$n"
    # With this plugin in a config our tsc writes diagnostics about Effect too, which Go does not have
    [[ $n != effect ]] || grep -rl --include='*tsconfig*.json' --exclude-dir=node_modules '@effect/language-service' "$G/make/effect" |
      xargs sed -i 's#"@effect/language-service"#"no-plugin"#'
    pack "$n" "$G/make/$n"
  done
  rm -rf "$dir" && git init -q "$dir"
  cd "$dir"
  git remote add origin https://github.com/typescript-eslint/typescript-eslint
  git fetch -q --depth 1 origin "$ESLINT" && git checkout -q FETCH_HEAD
  CI=1 npx -y pnpm@12.28.0 install --frozen-lockfile --ignore-scripts > "$G/make/eslint.log" 2>&1
  # packages/types/src/generated/ast-spec.ts is made by the build of the repo: the same three steps
  (export PATH=$dir/packages/ast-spec/node_modules/.bin:$dir/node_modules/.bin:$PATH
    cd packages/ast-spec && { "$G/go/embed/tsc" -b tsconfig.build.json --noCheck || true; }
    api-extractor run --local --config=api-extractor.json >> "$G/make/eslint.log" 2>&1
    cd ../types && tsx tools/copy-ast-spec.mts >> "$G/make/eslint.log" 2>&1)
  rm -rf packages/*/dist packages/*/*.tsbuildinfo
  test -s packages/types/src/generated/ast-spec.ts
  cd / && pack eslint "$dir"
}
s_golden() { rm -rf "$G/golden"; python3 "$G/gate-rest/run.py" --golden; }
s_clean() {
  local p
  for p in $(mount | grep -o "$G/repos/[^ ]*"); do sudo umount "$p"; done
  cd /
  chmod -R u+rwX "$G/tmp" "$HOME/go" # folders without write permission: overlay layers, the module cache of Go
  rm -rf "$G"/{make,tmp,out,bin,repos,tool,in,t,o,src,bins,unpack} "$HOME"/{lsp-api,cand,Code,.explore,go,boat-jobs,.cache,.npm,.local}
  du -sh "$G" "$HOME"
}

for stage in "${@:-env go dump ts repos golden clean}"; do
  for s in $stage; do echo "== $s"; "s_$s"; done
done
