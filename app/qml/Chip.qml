// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick

// One item of the bar, drawn like the key it makes on the Touch Bar.
Rectangle {
    id: c
    property var item: ({})
    property var app: null
    property bool selected: false
    property bool strip: false
    property bool fullColor: false
    property var look: null
    property int cols: Theme.colsOf(item)
    property string label: ""
    property bool ghost: false
    signal pressedItem
    signal dragStarted(real x, real y)
    signal dragMoved(real x, real y)
    signal dragEnded(real x, real y)
    signal resizeMoved(real x)
    property alias grabX: area.px

    // A user SVG that is not there falls back to the label, like the daemon.
    readonly property string iconName: {
        var name = Theme.iconOf(item)
        return name.endsWith(".svg") && app && (app.meta.svgIcons || []).indexOf(name) < 0 ? "" : name
    }
    readonly property bool isWorkspaces: item.type === "workspaces"
    readonly property color fg: look ? look.fg : Theme.glow
    readonly property bool isSpacer: item.type === "spacer"
    implicitHeight: 40
    // The bar's radius (0 to 30 on 58 px) on a 40 px chip.
    radius: look && look.radius !== undefined ? look.radius * 0.69 : 9
    color: isSpacer || isWorkspaces ? "transparent"
         : look ? (area.containsMouse || selected ? Qt.lighter(Theme.keyColor(look, iconName), 1.3) : Theme.keyColor(look, iconName))
         : (strip && !selected ? "transparent" : (area.containsMouse ? Theme.chipHover : (selected ? "#16203a" : Theme.chip)))
    border.width: selected ? 2 : 1
    border.color: selected ? Theme.ac : (isSpacer ? Theme.line2
                : (look && look.style === "outline" && !isWorkspaces ? look.key
                : (strip || look || isWorkspaces ? "transparent" : Theme.line2)))
    opacity: ghost ? 0.35 : 1
    activeFocusOnTab: true
    Accessible.role: Accessible.Button
    Accessible.name: label
    Accessible.onPressAction: c.pressedItem()
    Keys.onReturnPressed: c.pressedItem()
    Keys.onSpacePressed: c.pressedItem()
    Behavior on color { ColorAnimation { duration: 110 } }

    Icon {
        visible: !c.isSpacer && !c.isWorkspaces && item.type !== "now_playing" && c.iconName !== ""
        anchors.centerIn: parent
        name: c.iconName
        size: 22
        tint: Theme.iconTint(c.look, c.iconName, c.fullColor)
    }
    Text {
        visible: !c.isSpacer && !c.isWorkspaces && item.type !== "now_playing" && c.iconName === ""
        anchors.centerIn: parent
        width: parent.width - 8
        horizontalAlignment: Text.AlignHCenter
        elide: Text.ElideRight
        text: item.label || (item.icon ? item.icon.replace(/\.svg$/, "") : c.label).substring(0, 6)
        color: c.fg
        font.pixelSize: 12
    }
    // One numbered cell per workspace, the active one lit.
    Row {
        id: cells
        visible: c.isWorkspaces
        anchors.fill: parent
        anchors.margins: c.selected ? 3 : 0
        spacing: 2
        // A squeezed block shows as many cells as it has columns, around the active one.
        readonly property int count: Math.max(1, Math.min(4, c.cols, Theme.workspaces.length))
        readonly property int first: Math.max(0, Math.min(Theme.workspaces.length - count, Theme.workspaces.indexOf(Theme.activeWorkspace) - 1))
        readonly property var ids: c.isWorkspaces ? Theme.workspaces.slice(first, first + count) : []
        Repeater {
            model: cells.ids
            Rectangle {
                readonly property bool active: modelData === Theme.activeWorkspace
                readonly property color on: c.look ? c.look.active : Theme.glow
                width: (cells.width - cells.spacing * (cells.ids.length - 1)) / cells.ids.length
                height: cells.height
                radius: c.radius * 0.78
                color: active ? on : (c.look ? (c.look.vivid ? Qt.color(c.look.key) : Theme.keyColor(c.look, "")) : Theme.chip)
                border.width: !active && c.look && c.look.style === "outline" ? 1 : 0
                border.color: c.look ? c.look.key : "transparent"
                Text {
                    anchors.centerIn: parent
                    text: modelData
                    color: !parent.active ? c.fg : (parent.on.hslLightness > 0.6 ? "#101216" : "#ffffff")
                    font.pixelSize: 13
                    font.weight: parent.active ? Font.Bold : Font.Normal
                }
                // More of them a drag away.
                Icon {
                    readonly property bool before: index === 0 && cells.first > 0 && cells.count > 1
                    visible: before || (index === cells.ids.length - 1 && cells.count > 1 && cells.first + cells.count < Theme.workspaces.length)
                    anchors.verticalCenter: parent.verticalCenter
                    x: before ? 0 : parent.width - width
                    name: before ? "chevron-left" : "chevron-right"
                    size: 11
                    tint: Theme.mu
                }
            }
        }
    }
    Row {
        visible: c.isSpacer
        anchors.centerIn: parent
        spacing: 4
        Icon { name: "move-horizontal"; size: 16; tint: Theme.mu; anchors.verticalCenter: parent.verticalCenter }
        Text {
            text: Theme.colsOf(item)
            color: Theme.mu
            font.pixelSize: 12
            anchors.verticalCenter: parent.verticalCenter
        }
    }
    Row {
        visible: item.type === "now_playing"
        anchors.centerIn: parent
        spacing: 8
        Rectangle {
            width: 30; height: 30; radius: 5
            gradient: Gradient {
                orientation: Gradient.Horizontal
                GradientStop { position: 0; color: "#7aa2ff" }
                GradientStop { position: 1; color: "#b88cff" }
            }
        }
        Text {
            anchors.verticalCenter: parent.verticalCenter
            text: app ? app.tt("Artista - Título") : "Artista - Título"
            color: Theme.glow
            font.pixelSize: 12
        }
    }

    MouseArea {
        id: area
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: dragging ? Qt.ClosedHandCursor : Qt.PointingHandCursor
        property real px: 0
        property real py: 0
        property bool dragging: false
        onPressed: (m) => { px = m.x; py = m.y; dragging = false; c.pressedItem() }
        onPositionChanged: (m) => {
            if (!pressed)
                return
            if (!dragging && Math.hypot(m.x - px, m.y - py) > 6) {
                dragging = true
                var s = mapToItem(null, m.x, m.y)
                c.dragStarted(s.x, s.y)
            }
            if (dragging) {
                var p = mapToItem(null, m.x, m.y)
                c.dragMoved(p.x, p.y)
            }
        }
        onReleased: (m) => {
            if (dragging) {
                dragging = false
                var p = mapToItem(null, m.x, m.y)
                c.dragEnded(p.x, p.y)
            }
        }
        onCanceled: { if (dragging) { dragging = false; Dnd.cancel() } }
    }
    Rectangle {
        id: handle
        visible: !c.ghost && c.enabled && (area.containsMouse || grip.pressed || c.selected)
        anchors.right: parent.right
        anchors.verticalCenter: parent.verticalCenter
        width: 6
        height: 22
        radius: 3
        anchors.rightMargin: 3
        color: grip.containsMouse || grip.pressed ? Theme.ac : Theme.line2
        MouseArea {
            id: grip
            anchors.fill: parent
            anchors.margins: -5
            hoverEnabled: true
            cursorShape: Qt.SizeHorCursor
            onPressed: c.pressedItem()
            onPositionChanged: (m) => { if (pressed) c.resizeMoved(mapToItem(null, m.x, m.y).x) }
        }
    }
    Rectangle {
        anchors.fill: parent
        anchors.margins: -3
        radius: 12
        color: "transparent"
        border.width: 2
        border.color: Theme.ac
        visible: c.activeFocus
    }
}
