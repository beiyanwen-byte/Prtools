#!/usr/bin/env sh
# Prtools WSL/Linux 启动脚本（ENV-01：定位并启动 GUI 二进制，无解释器探测）。
set -eu

DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)
for name in prtools-gui prtools-worker; do
  if [ ! -f "$DIR/$name" ]; then
    printf '缺少程序 / Missing program: %s\n' "$DIR/$name" >&2
    exit 1
  fi
  if [ ! -x "$DIR/$name" ]; then
    printf '无执行权限 / Not executable: %s\n' "$DIR/$name" >&2
    printf '在程序目录运行 / Run in the package directory: chmod +x start-desktop.sh prtools-gui prtools-worker\n' >&2
    exit 1
  fi
done

# WSLg 默认 Wayland 下 Zink/libEGL 初始化失败会导致 GUI 退出；
# 在 Wayland 会话中改用 X11 + 软件渲染（Xvfb/Xwayland 均适用）。
if [ -n "${DISPLAY:-}" ] && { [ -n "${WAYLAND_DISPLAY:-}" ] || [ -n "${WAYLAND_SOCKET:-}" ]; }; then
  unset WAYLAND_DISPLAY WAYLAND_SOCKET
  LIBGL_ALWAYS_SOFTWARE=${LIBGL_ALWAYS_SOFTWARE:-1}
  export LIBGL_ALWAYS_SOFTWARE
fi

exec "$DIR/prtools-gui" "$@"
