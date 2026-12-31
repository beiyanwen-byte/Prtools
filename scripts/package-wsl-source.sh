#!/usr/bin/env bash
# Produce a standalone source + executable tree (WSL/Linux and Windows). Never write directly into a checkout.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd -P)
cd "$ROOT"
OUT=${1:-dist/wsl-source}
if [[ -e $OUT || -L $OUT ]]; then
  echo '输出路径必须不存在 / Choose a new output path' >&2
  exit 2
fi
mkdir -p "$(dirname "$OUT")"
stage=$(mktemp -d "$OUT.tmp.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
bash scripts/build-wsl-package.sh --skip-build --out "$stage/runtime"
docs=docs
if [[ ! -f docs/操作说明.md ]]; then docs=../prtools/docs; fi
while IFS= read -r file; do
  case "$file" in
    /*|*..*|'') echo 'Invalid manifest entry' >&2; exit 1 ;;
    .gitattributes) src=packaging/wsl/gitattributes ;;
    docs/*) src="$docs/${file#docs/}" ;;
    *) src=$file ;;
  esac
  [[ -f $src && ! -L $src ]] || { echo "Missing source: $file" >&2; exit 1; }
  mode=0644
  if [[ $file == *.sh ]]; then mode=0755; fi
  install -D -m "$mode" "$src" "$stage/runtime/$file"
done < packaging/wsl/source-files.txt
install -m 0644 packaging/windows/start-desktop.cmd "$stage/runtime/start-desktop.cmd"
for binary in Prtools.exe prtools-worker.exe; do
  if [[ ! -f target/release/$binary ]]; then
    echo "Missing native Windows artifact: target/release/$binary" >&2
    exit 1
  fi
  install -m 0755 "target/release/$binary" "$stage/runtime/$binary"
done
install -m 0644 packaging/wsl/source-README.md "$stage/runtime/README.md"
sed -i 's|(\.\./\.\./docs/|(docs/|g' "$stage/runtime/README.md"
guide="$stage/runtime/docs/操作说明.md"
sed -i '/^!\[.*\](images\/fine-grained-pat-permissions.png)$/d; /^## 七、测试/,$d' "$guide"
if ! grep -q '点击 ⇄' "$guide"; then
  sed -i '/^## 四、主要操作/a\
\n点击 ⇄ 交换 Base 与 Source 并自动重新比较。创建 PR 前请核对 Source → Base 合并方向。' "$guide"
fi
bash scripts/check-release-tree.sh --kind wsl-source "$stage/runtime"
mv -T "$stage/runtime" "$OUT"
