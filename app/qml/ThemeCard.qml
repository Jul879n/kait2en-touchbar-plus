// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick

// A theme of the gallery: a miniature bar drawn with its colors.
Rectangle {
    id: c
    property string text: ""
    property var look: null            // Theme.look(); null is the classic look
    property color plain: Theme.glow   // glyph color of the classic look
    property bool fullColor: false
    property bool checked: false
    signal clicked

    implicitHeight: 88
    radius: 12
    color: area.containsMouse ? Theme.chipHover : Theme.chip
    border.width: checked ? 2 : 1
    border.color: checked ? Theme.ac : Theme.line2
    activeFocusOnTab: true
    Accessible.role: Accessible.RadioButton
    Accessible.name: text
    Accessible.checked: checked
    Accessible.onPressAction: c.clicked()
    Keys.onReturnPressed: c.clicked()
    Keys.onSpacePressed: c.clicked()

    Rectangle {
        x: 8; y: 8
        width: parent.width - 16
        height: 44
        radius: 8
        color: "#000000"
        Row {
            id: keys
            anchors.centerIn: parent
            spacing: 4
            Repeater {
                model: ["sun", "volume-2", "play", "coffee"]
                Rectangle {
                    readonly property bool lit: index === 3 && c.look !== null
                    readonly property color content: lit ? (Qt.color(c.look.active).hslLightness > 0.6 ? "#101216" : "#ffffff")
                        : c.look ? Theme.iconTint(c.look, modelData, false) : (c.fullColor ? Theme.tint(modelData, true) : c.plain)
                    width: (c.width - 40) / 4
                    height: 32
                    radius: c.look && c.look.radius !== undefined ? Math.min(c.look.radius * 0.55, height / 2) : 7
                    color: lit ? c.look.active : (c.look ? Theme.keyColor(c.look, modelData) : "transparent")
                    border.width: !lit && (!c.look || c.look.style === "outline") ? 1 : 0
                    border.color: c.look ? c.look.key : Theme.line2
                    Icon { anchors.centerIn: parent; name: modelData; size: 16; tint: parent.content }
                }
            }
        }
    }
    Row {
        x: 12
        anchors.bottom: parent.bottom
        anchors.bottomMargin: 9
        spacing: 6
        Icon { visible: c.checked; name: "check"; size: 16; tint: Theme.ac; anchors.verticalCenter: parent.verticalCenter }
        Text {
            width: Math.min(implicitWidth, c.width - 46)
            elide: Text.ElideRight
            text: c.text
            color: Theme.tx
            font.pixelSize: 13
            font.weight: c.checked ? Font.DemiBold : Font.Medium
        }
    }
    Rectangle {
        anchors.fill: parent
        anchors.margins: -3
        radius: c.radius + 3
        color: "transparent"
        border.width: 2
        border.color: Theme.ac
        visible: c.activeFocus
    }
    MouseArea {
        id: area
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: c.clicked()
    }
}
