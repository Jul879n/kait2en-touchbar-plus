// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick

// Creates, edits or renames a theme of the user; the bar above previews the draft.
Card {
    id: d
    property var app
    property bool open: false
    property string mode: "new"      // "new", "edit" or "rename"
    property string old: ""
    property var draft: ({ key: "#1f1f23", fg: "#e8e8ec", active: "#8ab4f8", danger: "#ff453a", radius: 8, style: "filled" })
    property string problem: ""
    visible: open
    title: app.tt(mode === "new" ? "Nuevo tema" : mode === "edit" ? "Editar tema" : "Renombrar tema")
    Keys.onEscapePressed: d.open = false

    // A name not in use yet, from a template.
    function freeName(base) {
        var taken = (app.meta.themes || []).map((t) => t.name), name = base
        for (var n = 2; taken.indexOf(name) >= 0; n++)
            name = base + "-" + n
        return name
    }
    function show(how, theme) {
        mode = how
        var from = theme || app.meta.templates[0]
        old = how === "new" ? "" : from.name
        draft = { key: from.key, fg: from.fg, active: from.active, danger: from.danger, radius: from.radius, style: from.style }
        field.text = how === "new" ? freeName(from.name) : from.name
        problem = ""
        open = true
        Qt.callLater(() => field.focusInput.forceActiveFocus())
    }
    function set(key, value) {
        var next = Object.assign({}, draft)
        next[key] = value
        draft = next
    }
    function accept() {
        problem = app.themeAction({ action: "save", name: field.text.trim(), old: old, theme: draft })
        if (problem === "")
            open = false
    }

    Column {
    width: parent.width
    spacing: 12
    bottomPadding: 4

    Row {
        spacing: 10
        Text { anchors.verticalCenter: parent.verticalCenter; text: d.app.tt("Nombre del archivo"); color: Theme.mu; font.pixelSize: 12 }
        Input { id: field; fieldWidth: 280; label: d.app.tt("Nombre del archivo"); invalid: d.problem !== ""; onAccepted: d.accept() }
    }
    Text {
        visible: d.problem !== ""
        width: parent.width
        wrapMode: Text.WordWrap
        text: d.problem
        color: Theme.danger
        font.pixelSize: 12
    }
    Flow {
        visible: d.mode === "new"
        width: parent.width
        spacing: 6
        Repeater {
            model: d.app.meta.templates || []
            Btn {
                kind: "tab"
                text: modelData.label
                checked: d.draft.key === modelData.key && d.draft.fg === modelData.fg && d.draft.style === modelData.style
                onClicked: {
                    var keep = field.text !== "" && !(d.app.meta.templates || []).some((t) => field.text.indexOf(t.name) === 0)
                    d.draft = { key: modelData.key, fg: modelData.fg, active: modelData.active, danger: modelData.danger,
                                radius: modelData.radius, style: modelData.style }
                    if (!keep)
                        field.text = d.freeName(modelData.name)
                }
            }
        }
    }
    // Sample keys as the bar draws them: idle, lit, destructive.
    Rectangle {
        visible: d.mode !== "rename"
        width: parent.width
        height: 58
        radius: 8
        color: "#000000"
        Row {
            anchors.centerIn: parent
            spacing: 8
            Repeater {
                model: [{ icon: "sun" }, { icon: "volume-2" }, { icon: "coffee", on: true }, { text: "16:04" }, { text: d.app.tt("Cerrar"), bad: true }]
                Rectangle {
                    readonly property bool lit: !!modelData.on || !!modelData.bad
                    readonly property color solid: modelData.bad ? d.draft.danger : d.draft.active
                    readonly property color content: !lit ? d.draft.fg : (solid.hslLightness > 0.6 ? "#101216" : "#ffffff")
                    width: 104; height: 46
                    radius: Math.min(d.draft.radius * 46 / 58, height / 2)
                    color: lit ? solid : (d.draft.style === "filled" ? d.draft.key : "transparent")
                    border.width: !lit && d.draft.style === "outline" ? 1.5 : 0
                    border.color: d.draft.key
                    Icon { visible: !!modelData.icon; anchors.centerIn: parent; name: modelData.icon || ""; size: 22; tint: parent.content }
                    Text { visible: !!modelData.text; anchors.centerIn: parent; text: modelData.text || ""; color: parent.content; font.pixelSize: 15 }
                }
            }
        }
    }
    Column {
        visible: d.mode !== "rename"
        width: parent.width
        ColorRow { title: d.app.tt("Teclas o borde"); value: d.draft.key; onPicked: (c) => d.set("key", c) }
        ColorRow { title: d.app.tt("Texto e íconos"); value: d.draft.fg; onPicked: (c) => d.set("fg", c) }
        ColorRow { title: d.app.tt("Activo"); value: d.draft.active; onPicked: (c) => d.set("active", c) }
        ColorRow { title: d.app.tt("Peligro"); value: d.draft.danger; onPicked: (c) => d.set("danger", c) }
        StepRow {
            last: true
            title: d.app.tt("Radio de las esquinas")
            value: d.draft.radius
            from: 0; to: 30; step: 1
            onMoved: (v) => d.set("radius", v)
        }
    }
    Row {
        visible: d.mode !== "rename"
        spacing: 6
        Repeater {
            model: [["filled", "Relleno"], ["outline", "Contorno"], ["flat", "Sin teclas"]]
            Btn { kind: "tab"; text: d.app.tt(modelData[1]); checked: d.draft.style === modelData[0]; onClicked: d.set("style", modelData[0]) }
        }
    }
    Row {
        anchors.right: parent.right
        spacing: 8
        Btn { text: d.app.tt("Cancelar"); onClicked: d.open = false }
        Btn { kind: "primary"; text: d.app.tt("Guardar tema"); onClicked: d.accept() }
    }
    }
}
