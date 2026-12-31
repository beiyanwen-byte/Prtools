#!/usr/bin/env bash
# Prtools 发布树边界核查 / Release-tree boundary check（AC-N41 / AC-N42 / AGENTS.md）
#
# 用法：
#   scripts/check-release-tree.sh [--kind wsl|wsl-source|full|full-source] [DIR]
#     --kind wsl   （默认）检查 WSL/Linux 免安装包（prtools-gui + prtools-worker + 脚本 + 文档）
#     --kind wsl-source 检查含 Rust 源码清单和 Windows EXE 的 WSL/Linux 补充包。
#     --kind full-source 检查源码、文档、WSL/Linux 程序和 Windows 原生程序的双平台交付树。
#     --kind full  检查完整 Prtools 发布树（Prtools.exe + prtools-worker.exe + Linux worker +
#                  三平台启动脚本 + README + docs/操作说明.md + .gitignore）
#     DIR          待检查目录，默认 <repo>/dist/wsl
#
# 退出码 0 = 通过；1 = 存在越界/缺失/可疑内容。
set -u

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
KIND="wsl"
DIR=""
while [ $# -gt 0 ]; do
  case "$1" in
    --kind)
      [ $# -ge 2 ] || { echo "--kind 需要参数（wsl|full）" >&2; exit 2; }
      KIND="$2"
      shift 2
      ;;
    -h|--help)
      sed -n '2,14p' "$0"
      exit 0
      ;;
    --*)
      echo "未知参数: $1" >&2
      exit 2
      ;;
    *)
      [ -z "$DIR" ] || { echo "多余参数: $1" >&2; exit 2; }
      DIR="$1"
      shift
      ;;
  esac
done

case "$KIND" in
  wsl|wsl-source)
    [ -n "$DIR" ] || DIR="$ROOT/dist/wsl"
    REQUIRED=(
      ".gitignore"
      "README.md"
      "docs/操作说明.md"
      "prtools-gui"
      "prtools-worker"
      "start-desktop.sh"
    )
    ALLOWED=(
      ".gitignore"
      "README.md"
      "docs/操作说明.md"
      "prtools-gui"
      "prtools-worker"
      "start-desktop.sh"
    )
    BINARIES=("prtools-gui" "prtools-worker")
    if [ "$KIND" = wsl-source ]; then
      mapfile -t SOURCE_FILES < "$ROOT/packaging/wsl/source-files.txt" || exit 1
      REQUIRED+=("${SOURCE_FILES[@]}")
      ALLOWED+=("${SOURCE_FILES[@]}")
      ALLOWED+=("scripts/generate-tls-fixtures.sh")
      REQUIRED+=("Prtools.exe" "prtools-worker.exe" "start-desktop.cmd")
      ALLOWED+=("Prtools.exe" "prtools-worker.exe" "start-desktop.cmd")
      BINARIES+=("Prtools.exe" "prtools-worker.exe")
    fi
    ;;
  full)
    [ -n "$DIR" ] || DIR="$ROOT/dist/release"
    REQUIRED=(
      ".gitignore"
      "Prtools.exe"
      "README.md"
      "docs/操作说明.md"
      "prtools-worker"
      "prtools-worker.exe"
      "start-desktop.cmd"
      "start-desktop.command"
      "start-desktop.sh"
    )
    ALLOWED=(
      ".gitignore"
      "Prtools.exe"
      "README.md"
      "docs/操作说明.md"
      "prtools-worker"
      "prtools-worker.exe"
      "start-desktop.cmd"
      "start-desktop.command"
      "start-desktop.sh"
    )
    BINARIES=("Prtools.exe" "prtools-worker.exe" "prtools-worker")
    ;;
  full-source)
    [ -n "$DIR" ] || DIR="$ROOT/dist/release-source"
    mapfile -t SOURCE_FILES < "$ROOT/packaging/wsl/source-files.txt" || exit 1
    REQUIRED=(
      ".gitignore" "README.md" "Cargo.toml" "Cargo.lock"
      "Prtools.exe" "prtools-worker.exe" "prtools-worker"
      "start-desktop.cmd" "start-desktop.sh"
      "docs/操作说明.md" "docs/功能需求与规则.md" "docs/接口文档.md"
      "${SOURCE_FILES[@]}"
    )
    ALLOWED=("${REQUIRED[@]}" "prtools-gui" "prtools-worker")
    BINARIES=("Prtools.exe" "prtools-worker.exe" "prtools-worker" "prtools-gui")
    ;;
  *)
    echo "未知 --kind: $KIND（可用 wsl|wsl-source|full|full-source）" >&2
    exit 2
    ;;
esac

FAIL=0
PASS=0
fail() { FAIL=$((FAIL + 1)); echo "  [FAIL] $1"; }
pass() { PASS=$((PASS + 1)); echo "  [PASS] $1"; }

echo "== Prtools 发布树边界核查 / Release-tree boundary check =="
echo "目录 / Dir: $DIR"
echo "类型 / Kind: $KIND"
echo

if [ ! -d "$DIR" ]; then
  echo "[FAIL] 目录不存在 / directory not found: $DIR" >&2
  exit 1
fi

# ---- 1. 存在性 ----
echo "-- 1/4 必需文件 / Required files"
for f in "${REQUIRED[@]}"; do
  if [ -f "$DIR/$f" ] && [ ! -L "$DIR/$f" ]; then
    pass "存在 $f"
  else
    fail "缺少必需文件（或为符号链接）: $f"
  fi
done
echo

# ---- 2. 允许清单（严格白名单）----
echo "-- 2/4 白名单与目录结构 / Allowlist"
EXTRA_FILE="$(mktemp "${TMPDIR:-/tmp}/prtools-tree-extra.XXXXXX")" || exit 1
while IFS= read -r line; do
  [ -n "$line" ] || continue
  ty="${line%% *}"
  rel="${line#* }"
  if [ "$ty" = "d" ]; then
    ok=0
    for a in "${ALLOWED[@]}"; do
      if [[ "$a" == "$rel/"* ]]; then ok=1; break; fi
    done
    [ "$ok" -eq 1 ] || printf 'DIR %s\n' "$rel" >> "$EXTRA_FILE"
    continue
  fi
  if [ "$ty" = "l" ]; then
    printf 'SYMLINK %s\n' "$rel" >> "$EXTRA_FILE"
    continue
  fi
  ok=0
  for a in "${ALLOWED[@]}"; do
    if [ "$rel" = "$a" ]; then
      ok=1
      break
    fi
  done
  [ "$ok" -eq 1 ] || printf '%s\n' "$rel" >> "$EXTRA_FILE"
done < <(cd "$DIR" && find . -mindepth 1 -printf '%y %P\n')

if [ -s "$EXTRA_FILE" ]; then
  sed 's/^/    /' "$EXTRA_FILE"
  fail "发布树包含白名单之外的条目（见上）"
else
  pass "发布树仅包含白名单文件"
fi
rm -f "$EXTRA_FILE"
echo

# ---- 3. 可执行与二进制形态 ----
echo "-- 3/4 可执行与平台形态 / Executables"
for b in "${BINARIES[@]}"; do
  [ -f "$DIR/$b" ] || continue
  if [ "$b" = "Prtools.exe" ] || [ "$b" = "prtools-worker.exe" ]; then
    magic=$(head -c 2 "$DIR/$b" | od -An -tx1 | tr -d ' \n')
    if [ "$magic" = "4d5a" ]; then
      pass "$b 为 Windows PE（MZ）"
    else
      fail "$b 不是 Windows PE 可执行文件（magic=$magic）"
    fi
  else
    magic=$(head -c 4 "$DIR/$b" | od -An -tx1 | tr -d ' \n')
    if [ "$magic" = "7f454c46" ]; then
      pass "$b 为 Linux ELF"
    else
      fail "$b 不是 Linux ELF（magic=$magic）"
    fi
    if [ ! -x "$DIR/$b" ]; then
      fail "$b 缺少可执行权限"
    else
      pass "$b 具有可执行权限"
    fi
  fi
done
for s in start-desktop.sh start-desktop.command; do
  if [ -f "$DIR/$s" ]; then
    if [ -x "$DIR/$s" ]; then
      pass "$s 具有可执行权限"
    else
      fail "$s 缺少可执行权限"
    fi
  fi
done
# 启动脚本不得再含 Python/Tk 探测逻辑（ENV-01）。
for s in start-desktop.sh start-desktop.command start-desktop.cmd; do
  [ -f "$DIR/$s" ] || continue
  if grep -nE 'python|pyw|tkinter|TkVersion|TK_SILENCE' "$DIR/$s" >/dev/null 2>&1; then
    fail "$s 仍包含 Python/Tk 探测逻辑"
  else
    pass "$s 无 Python/Tk 探测逻辑"
  fi
done
echo

# ---- 4. 敏感内容与禁止项 ----
echo "-- 4/4 凭据/私有路径/禁止项 / Hygiene"
TEXT_FILES=()
while IFS= read -r f; do
  case "$f" in
    *.md|*.sh|*.cmd|*.command|*.rs|*.toml|*.lock|*.txt|.gitignore|.gitattributes) TEXT_FILES+=("$f") ;;
  esac
done < <(cd "$DIR" && find . -type f -printf '%P\n')

HITS=""
if [ "${#TEXT_FILES[@]}" -gt 0 ]; then
  HITS=$(cd "$DIR" && grep -lE '(ghp_|gho_|ghu_|ghs_|ghr_|github_pat_)[A-Za-z0-9_]{20,}|/home/[p]eter|/mnt/c/[U]sers/|C:\\[U]sers\\' "${TEXT_FILES[@]}" 2>/dev/null || true)
fi
if [ -n "$HITS" ]; then
  echo "$HITS" | head -10 | sed 's/^/    /'
  fail "文本文档/脚本中发现疑似凭据或私有路径"
else
  pass "文本文档/脚本未发现疑似凭据或私有路径"
fi

FORBIDDEN=$(cd "$DIR" && find . \( -name '.preferences*.json' -o -name 'desktop.log*' -o -name 'AGENTS.md' -o -name 'EXPLORATION.md' -o -name '*.py' -o -name '*.js' -o -name '*.html' -o -name '*.png' -o -name '*.jpg' \) -printf '%P\n')
if [ -n "$FORBIDDEN" ]; then
  echo "$FORBIDDEN" | sed 's/^/    /'
  fail "发现禁止纳入发布树的文件"
else
  pass "无测试/旧网页/截图/内部笔记/本机偏好或日志"
fi
echo

echo "== 结果 / Result: PASS=$PASS FAIL=$FAIL =="
[ "$FAIL" -eq 0 ]
