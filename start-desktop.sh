#!/usr/bin/env sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
cd "$SCRIPT_DIR"

probe_tk() {
    "$1" -c 'import sys
try:
    import tkinter
except (ImportError, RuntimeError, OSError):
    sys.exit(2)
sys.exit(0 if tkinter.TkVersion >= 8.6 else 1)' 2>/dev/null
}

OLD_TK_WARNING='检测到旧系统 Tk (<8.6)，建议安装 python.org 官方 Python (自带 Tk 9.0) 或执行 brew install python-tk / Old system Tk (<8.6) detected; install python.org Python (Tk 9.0) or run brew install python-tk'

candidates=""
fallback=""
seen=""

add_candidate() {
    [ -n "$1" ] || return 0
    [ -x "$1" ] || return 0
    case "$seen" in
        *"|$1|"*) return 0 ;;
    esac
    candidates="$candidates$1
"
    seen="$seen|$1"
}

for pattern in /opt/homebrew/bin/python3.* /usr/local/bin/python3.*; do
    for candidate in $pattern; do
        [ -x "$candidate" ] || continue
        case "${candidate##*/}" in
            python3.[0-9]*) add_candidate "$candidate" ;;
        esac
    done
done

for name in python3 python; do
    if resolved=$(command -v "$name" 2>/dev/null); then
        add_candidate "$resolved"
    fi
done
add_candidate /usr/bin/python3

old_ifs=$IFS
IFS='
'
for candidate in $candidates; do
    IFS=$old_ifs
    status=0
    probe_tk "$candidate" || status=$?
    if [ "$status" -eq 0 ]; then
        exec "$candidate" app/desktop_gui.py
    fi
    if [ "$status" -eq 1 ] && [ -z "$fallback" ]; then
        fallback="$candidate"
    fi
    IFS='
'
done
IFS=$old_ifs

if [ -n "$fallback" ]; then
    printf '%s\n' "$OLD_TK_WARNING" >&2
    TK_SILENCE_DEPRECATION=1
    export TK_SILENCE_DEPRECATION
    exec "$fallback" app/desktop_gui.py
fi

printf '%s\n' 'Python 3 is required. Install Python 3 with Tk support, then try again.' >&2
exit 1
