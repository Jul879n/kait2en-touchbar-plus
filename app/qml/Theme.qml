// SPDX-License-Identifier: GPL-3.0-or-later
pragma Singleton
import QtQuick

QtObject {
    readonly property color bg: "#0f1115"
    readonly property color s1: "#171a21"
    readonly property color s2: "#1f232c"
    readonly property color tx: "#eef1f6"
    readonly property color mu: "#a3acbd"
    readonly property color ac: "#7aa2ff"
    readonly property color acb: "#0b1a44"
    readonly property color line: "#2a2f3a"
    readonly property color line2: "#687187"
    readonly property color chip: "#12151c"
    readonly property color chipHover: "#1c212b"
    readonly property color glow: "#dce6ff"
    readonly property color danger: "#ff6b81"

    // Icon colors of the "full color" mode; must match `full_tint` in the daemon.
    readonly property var full: ({
        "volume-2": "#4da3ff", "bluetooth": "#4da3ff", "bluetooth-off": "#4da3ff", "sliders-horizontal": "#4da3ff",
        "wifi": "#4da3ff", "wifi-off": "#4da3ff", "clock": "#4da3ff",
        "sun": "#ffc83d", "sun-moon": "#ffc83d", "coffee": "#ffc83d", "cloud-sun": "#ffc83d", "keyboard": "#ffc83d", "moon": "#ffc83d",
        "play": "#ff9f45", "pause": "#ff9f45", "timer": "#ff9f45",
        "battery-full": "#4cd964", "battery-medium": "#4cd964", "battery-charging": "#4cd964", "check": "#4cd964", "thumbs-up": "#4cd964",
        "camera": "#ff6b81", "smile": "#ff6b81", "laugh": "#ff6b81", "heart": "#ff6b81", "flame": "#ff6b81",
        "party-popper": "#ff6b81", "thermometer": "#ff6b81", "battery-low": "#ff6b81",
        "bell-off": "#b88cff", "calendar": "#b88cff", "app-window": "#b88cff", "cpu": "#b88cff", "memory-stick": "#b88cff",
        "cloud": "#7fd4ff", "cloud-fog": "#7fd4ff", "cloud-drizzle": "#7fd4ff", "cloud-rain": "#7fd4ff",
        "cloud-snow": "#7fd4ff", "cloud-lightning": "#7fd4ff", "fan": "#7fd4ff", "arrow-down-up": "#7fd4ff"
    })

    function tint(name, fullColor) {
        return fullColor && full[name] ? full[name] : glow
    }

    // Colors of a bar theme for the preview; null is the classic look.
    function look(theme, dms, themes) {
        var own = (themes || []).find((t) => t.name === theme)
        if (own)
            return { key: own.key, fg: own.fg, active: own.active, vivid: false, radius: own.radius, style: own.style }
        if (theme === "macos")
            return { key: "#2c2c2e", fg: "#ffffff", active: "#0a84ff", vivid: false }
        if (theme === "vivid")
            return { key: "#12151c", fg: "#dce6ff", active: "#4da3ff", vivid: true }
        if (theme === "dms" && dms)
            return { key: dms.key, fg: dms.fg, active: dms.active, vivid: false }
        return null
    }
    function iconTint(look, name, fullColor) {
        if (!look) return tint(name, fullColor)
        return look.vivid ? (full[name] || look.fg) : look.fg
    }
    function keyColor(look, name) {
        if (look.style && look.style !== "filled")
            return Qt.color("transparent")
        return look.vivid ? Qt.alpha(full[name] || look.fg, 0.24) : Qt.color(look.key)
    }

    readonly property var chipIcons: ({
        "controls": "sliders-horizontal", "playback": "play", "brightness": "sun", "volume": "volume-2",
        "keyboard_light": "keyboard", "screenshot": "camera", "emoji": "smile", "windows": "app-window", "apps": "layout-grid", "close_window": "x",
        "pomodoro": "timer", "weather": "cloud-sun", "battery": "battery-full", "cpu": "cpu",
        "memory": "memory-stick", "temperature": "thermometer", "fan": "fan", "network": "arrow-down-up",
        "next_event": "calendar", "clock": "clock", "now_playing": "play", "hilda": "smile", "workspaces": "layout-grid"
    })
    readonly property var toggleIcons: ({
        "dnd": "bell-off", "night_light": "sun-moon", "caffeine": "coffee", "wifi": "wifi", "bluetooth": "bluetooth"
    })
    // The bar is a grid of 24 columns; widths below must match `widget_cols` and the cells of the daemon.
    readonly property int gridCols: 24
    readonly property var itemCols: ({
        "playback": 6, "volume": 8, "brightness": 4, "keyboard_light": 4, "now_playing": 8, "network": 4, "next_event": 4, "hilda": 4
    })
    // Keys an item is made of: a span can't be narrower than that.
    readonly property var itemCells: ({ "playback": 3, "volume": 4, "brightness": 2, "keyboard_light": 2, "hilda": 2 })
    // One column per existing workspace; a sample outside Hyprland.
    property var workspaces: [1, 2, 3, 4]
    property int activeWorkspace: 1
    // A block of at most four cells that follows the active one, like `workspace_window`.
    readonly property int workspaceBlock: Math.min(4, workspaces.length)
    readonly property int workspaceFirst: Math.max(0, Math.min(workspaces.length - 4, workspaces.indexOf(activeWorkspace) - 1))
    function naturalCols(item) { return item.type === "workspaces" ? workspaceBlock : itemCols[item.type] || 2 }
    function minCols(item) { return item.type === "workspaces" ? workspaceBlock : itemCells[item.type] || 1 }
    function colsOf(item) {
        var span = item.span ? item.span : naturalCols(item)
        return Math.max(minCols(item), Math.min(gridCols, span))
    }
    function iconOf(item) {
        if (item.type === "key")
            return item.app ? "app:" + item.app : (item.icon || "")
        if (item.type === "toggle")
            return toggleIcons[item.what] || ""
        return chipIcons[item.type] || ""
    }
}
