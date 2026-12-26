#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Claude Code hook: tells the Touch Bar island what a session is doing. The
# hook JSON arrives on stdin. It prints nothing and always exits 0, so it can
# never block a tool or answer a permission prompt.
bin="${KAIT2EN_TOUCHBAR_BIN:-$HOME/.local/bin/kait2en-touchbar-plus}"
[ -x "$bin" ] && timeout 3 "$bin" --claude-hook >/dev/null 2>&1
exit 0
