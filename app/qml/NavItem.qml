// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick

// A section of the side navigation: icon over its name.
Rectangle {
    id: n
    property string icon: ""
    property string text: ""
    property bool checked: false
    signal clicked

    implicitWidth: 76
    implicitHeight: 58
    radius: 12
    color: checked ? Theme.ac : (area.containsMouse ? Theme.s2 : "transparent")
    activeFocusOnTab: true
    Accessible.role: Accessible.PageTab
    Accessible.name: text
    Accessible.checked: checked
    Accessible.onPressAction: n.clicked()
    Keys.onReturnPressed: n.clicked()
    Keys.onSpacePressed: n.clicked()
    Behavior on color { ColorAnimation { duration: 120 } }

    Column {
        anchors.centerIn: parent
        spacing: 5
        Icon { anchors.horizontalCenter: parent.horizontalCenter; name: n.icon; size: 20; tint: n.checked ? Theme.acb : Theme.tx }
        Text {
            anchors.horizontalCenter: parent.horizontalCenter
            text: n.text
            color: n.checked ? Theme.acb : Theme.tx
            font.pixelSize: 11
            font.weight: n.checked ? Font.DemiBold : Font.Medium
        }
    }
    Rectangle {
        anchors.fill: parent
        anchors.margins: n.checked ? -3 : 0
        radius: n.radius + (n.checked ? 3 : 0)
        color: "transparent"
        border.width: 2
        border.color: Theme.ac
        visible: n.activeFocus
    }
    MouseArea {
        id: area
        anchors.fill: parent
        hoverEnabled: true
        cursorShape: Qt.PointingHandCursor
        onClicked: n.clicked()
    }
}
