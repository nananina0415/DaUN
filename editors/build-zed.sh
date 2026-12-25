#!/usr/bin/env bash
# Zed 확장을 빌드해 설치할 수 있는 폴더로 만든다. 개발 셸(nix develop)에서 실행한다.
#   editors/build-zed.sh [출력 폴더]   기본: target/zed-extension
# --install 을 붙이면 이 컴퓨터의 Zed 확장 폴더에 설치한다.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
install=
[ "${1:-}" = --install ] && { install=1; shift; }
out=$(realpath -m "${1:-$root/target/zed-extension}")
ts=$root/editors/tree-sitter-daun
zed=$root/editors/zed
build=$root/target/zed-build

rm -rf "$out"
mkdir -p "$out/grammars" "$out/languages" "$build"
cp "$zed/extension.toml" "$out/"
cp -rL "$zed/languages/daun" "$out/languages/"

# Zed 는 문법을 위치 독립 wasm 모듈로 읽는다. 표준 라이브러리는 Zed 쪽에서 제공한다.
"$WASI_CC" -fPIC -shared -nostdlib -Os -Wl,--no-entry -Wl,--export=tree_sitter_daun -Wl,--allow-undefined \
  -o "$out/grammars/daun.wasm" -I "$ts/src" "$ts/src/parser.c" "$ts/src/scanner.c"

(cd "$zed" && CARGO_TARGET_DIR="$build" cargo build -q --release --target wasm32-unknown-unknown)
wasm-tools component new "$build/wasm32-unknown-unknown/release/zed_daun.wasm" -o "$out/extension.wasm"
grep -q '^\[lib\]' "$out/extension.toml" ||
  printf '\n[lib]\nkind = "Rust"\nversion = "0.7.0"\n' >> "$out/extension.toml"

if [ -n "$install" ]; then
  dest=${XDG_DATA_HOME:-$HOME/.local/share}/zed/extensions/installed/daun
  rm -rf "$dest"
  mkdir -p "$(dirname "$dest")"
  cp -r "$out" "$dest"
  echo "설치: $dest"
fi
echo "만듦: $out"
