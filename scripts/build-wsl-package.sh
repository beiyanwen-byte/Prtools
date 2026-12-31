#!/usr/bin/env bash
# 组装 Prtools WSL/Linux 发布包（AC-N41 边界）并运行边界核查。
#
# 用法：
#   scripts/build-wsl-package.sh [--skip-build] [--out DIR]
#   默认：先 cargo build --release -p prtools-gui -p prtools-worker，
#         再组装到 <repo>/dist/wsl 并运行 scripts/check-release-tree.sh。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
export PATH="$HOME/.cargo/bin:$PATH"

SKIP_BUILD=0
OUT="$ROOT/dist/wsl"
while [ $# -gt 0 ]; do
  case "$1" in
    --skip-build) SKIP_BUILD=1; shift ;;
    --out)
      [ $# -ge 2 ] || { echo "--out 需要目录参数" >&2; exit 2; }
      OUT="$2"
      shift 2
      ;;
    -h|--help)
      sed -n '2,9p' "$0"
      exit 0
      ;;
    *)
      echo "未知参数: $1" >&2
      exit 2
      ;;
  esac
done

OUT_ABS="$(cd "$(dirname "$OUT")" 2>/dev/null && pwd || true)"
if [ -z "$OUT_ABS" ]; then
  mkdir -p "$(dirname "$OUT")"
  OUT_ABS="$(cd "$(dirname "$OUT")" && pwd)"
fi
OUT="$OUT_ABS/$(basename "$OUT")"
case "$OUT" in
  /|"$ROOT"|"$HOME")
    echo "拒绝输出到危险目录: $OUT" >&2
    exit 2
    ;;
esac

BRANCH="$(cd "$ROOT/.." && pwd >/dev/null 2>&1 && git -C "$ROOT/.." branch --show-current 2>/dev/null || true)"
echo "工作区分支 / Branch: ${BRANCH:-unknown}"
if [ "$BRANCH" != "prtools-rust-release" ]; then
  echo "警告：当前分支不是 prtools-rust-release（发布前请确认已切换新分支）。" >&2
fi

if [ "$SKIP_BUILD" -eq 0 ]; then
  echo "构建 release 二进制 / Building release binaries..."
  cargo build --release --offline --locked -p prtools-gui -p prtools-worker
fi
for bin in prtools-gui prtools-worker; do
  if [ ! -x "$ROOT/target/release/$bin" ]; then
    echo "未找到 release 二进制: target/release/$bin（先运行 cargo build --release -p prtools-gui -p prtools-worker）" >&2
    exit 1
  fi
done

if [ -e "$OUT/.git" ] || [ -L "$OUT" ] || [ -e "$OUT/.preferences.json" ]; then
  echo '拒绝覆盖仓库或本地配置 / Use a separate staging directory' >&2
  exit 2
fi
STAGE=$(mktemp -d "$OUT.tmp.XXXXXXXX")
mkdir -p "$STAGE/docs"
cleanup() { rm -rf "$STAGE"; }
trap cleanup EXIT

install -m 0755 "$ROOT/target/release/prtools-gui" "$STAGE/prtools-gui"
install -m 0755 "$ROOT/target/release/prtools-worker" "$STAGE/prtools-worker"
install -m 0755 "$ROOT/packaging/wsl/start-desktop.sh" "$STAGE/start-desktop.sh"
install -m 0644 "$ROOT/packaging/wsl/README.md" "$STAGE/README.md"
install -m 0644 "$ROOT/packaging/wsl/gitignore" "$STAGE/.gitignore"
DOCS="$ROOT/docs"
if [ ! -f "$DOCS/操作说明.md" ]; then DOCS="$ROOT/../prtools/docs"; fi
install -m 0644 "$DOCS/操作说明.md" "$STAGE/docs/操作说明.md"
bash "$ROOT/scripts/check-release-tree.sh" --kind wsl "$STAGE"

rm -rf "$OUT"
mv "$STAGE" "$OUT"
trap - EXIT

echo
echo
echo "WSL/Linux 发布包已生成 / Package ready: $OUT"
