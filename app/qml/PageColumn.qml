// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick

// A scrolling page whose cards share the same centered column.
Scroll {
    id: s
    default property alias content: col.data
    property int maxWidth: 760
    property int side: 24
    Column {
        id: col
        x: (s.width - width) / 2
        y: 4
        width: Math.min(s.maxWidth, s.width - 2 * s.side)
        spacing: 14
        bottomPadding: 28
    }
}
