// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick

// The palette and the inspector of the item selected on the bar above.
Item {
    id: page
    property var app
    property var stage
    property string query: ""
    function plain(text) { return text.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase() }
    // The palette by category, filtered by the search text.
    function paletteGroups(filter) {
        var types = app.meta.types, toggles = app.meta.toggles, k
        var groups = [
            ["Controles", ["controls", "brightness", "keyboard_light", "volume", "screenshot"]],
            ["Multimedia", ["playback", "now_playing"]],
            ["Información", ["clock", "weather", "battery", "cpu", "memory", "temperature", "fan", "network", "next_event", "pomodoro"]],
            ["Interruptores", []],
            ["Apps y escritorios", ["workspaces", "apps", "windows", "close_window", "emoji"]],
            ["Diseño", ["spacer", "hilda"]]
        ]
        var wanted = plain(filter.trim()), out = []
        for (var g = 0; g < groups.length; g++) {
            var name = app.tt(groups[g][0]), entries = []
            for (var i = 0; i < groups[g][1].length; i++) {
                k = groups[g][1][i]
                if (!types[k]) continue
                entries.push({ item: k === "spacer" ? { type: k, span: 1 } : { type: k }, text: types[k],
                               icon: k === "spacer" ? "move-horizontal" : (Theme.chipIcons[k] || "") })
            }
            if (groups[g][0] === "Interruptores")
                for (k in toggles)
                    entries.push({ item: { type: "toggle", what: k }, text: toggles[k], icon: Theme.toggleIcons[k] || "" })
            entries = entries.filter((e) => plain(e.text + " " + name).indexOf(wanted) >= 0)
            if (entries.length) out.push({ title: name, entries: entries })
        }
        return out
    }

    Column {
        id: paletteHead
        width: inspector.x - 16
        spacing: 10
        Heading { text: app.tt("Paleta") }
        Flow {
            width: parent.width
            spacing: 8
            Input {
                width: Math.min(parent.width, 240)
                label: app.tt("Buscar en la paleta")
                placeholder: label
                onEdited: (v) => page.query = v
            }
            Btn { icon: "plus"; text: app.tt("Tecla personalizada…"); onClicked: app.editItem(null, (item) => page.stage.addItem(item), true) }
            Btn { icon: "app-window"; text: app.tt("Aplicación…"); onClicked: app.pickApp((id) => page.stage.addItem({ type: "key", app: id })) }
        }
    }

    Scroll {
        id: paletteScroll
        width: inspector.x - 16
        anchors.top: paletteHead.bottom
        anchors.topMargin: 10
        anchors.bottom: parent.bottom
        Column {
            x: 4
            width: paletteScroll.width - 14
            spacing: 14
            topPadding: 4
            bottomPadding: 18
            Text { visible: page.query === ""; width: parent.width; wrapMode: Text.WordWrap; color: Theme.mu; font.pixelSize: 13; text: app.tt("Arrastre a la barra: a la izquierda del divisor va a la zona de app; a la derecha, al strip fijo. Con un clic se agrega a la zona de app, o al strip si tiene un ítem del strip seleccionado.") }
            Text { visible: groupList.count === 0; color: Theme.mu; font.pixelSize: 13; text: app.tt("Sin resultados.") }
            Repeater {
                id: groupList
                model: page.paletteGroups(page.query)
                Column {
                    width: parent.width
                    spacing: 8
                    Heading { text: modelData.title; color: Theme.mu; font.pixelSize: 13 }
                    Flow {
                        width: parent.width
                        spacing: 8
                        Repeater {
                            model: modelData.entries
                            Pill {
                                icon: modelData.icon
                                text: modelData.text
                                tint: Theme.tint(modelData.icon, page.stage.fullColor)
                                onActivated: page.stage.addItem(JSON.parse(JSON.stringify(modelData.item)))
                                onDragStarted: (x, y) => { Dnd.begin(text, icon, tint, { from: null, item: modelData.item, grabX: (Theme.colsOf(modelData.item) * (page.stage.colW + page.stage.gap) - page.stage.gap) / 2 }); Dnd.move(x, y) }
                                onDragMoved: (x, y) => Dnd.move(x, y)
                                onDragEnded: (x, y) => Dnd.end(x, y)
                            }
                        }
                    }
                }
            }
        }
    }

    Rectangle {
        id: inspector
        anchors.right: parent.right
        anchors.top: parent.top
        anchors.bottom: parent.bottom
        width: 300
        radius: 14
        color: Theme.s2
        border.width: 1
        border.color: Theme.line

        Scroll {
            anchors.fill: parent
            anchors.margins: 1
            Column {
                id: insp
                x: 16
                y: 16
                width: inspector.width - 34
                spacing: 12
                bottomPadding: 16
                readonly property var item: { app.rev; page.stage.sel; return page.stage.selected() }
                readonly property var profile: { app.rev; page.stage.tabsRev; return page.stage.zone === "default" ? null : page.stage.st.layout.profile[page.stage.zone] }

                Heading { text: app.tt("Inspector") }
                Text {
                    visible: insp.item === null
                    width: parent.width
                    text: app.tt("Elija un ítem de la barra.")
                    color: Theme.tx
                    font.pixelSize: 14
                    wrapMode: Text.WordWrap
                }
                Text {
                    visible: insp.item === null
                    width: parent.width
                    text: app.tt("Con el teclado: Tab elige un ítem, Espacio lo selecciona, Alt+flechas lo mueve, Supr lo quita y Esc lo suelta.")
                    color: Theme.mu
                    font.pixelSize: 13
                    wrapMode: Text.WordWrap
                }
                Btn {
                    visible: insp.item === null && insp.profile !== null
                    text: app.tt("Editar perfil")
                    icon: "app-window"
                    onClicked: app.page = 1
                }
                    Column {
                        visible: insp.item !== null
                        width: parent.width
                        spacing: 12
                        Text {
                            width: parent.width
                            text: insp.item ? page.stage.labelOf(insp.item) : ""
                            color: Theme.tx
                            font.pixelSize: 17
                            font.weight: Font.DemiBold
                            wrapMode: Text.WordWrap
                        }
                        Text {
                            visible: text !== ""
                            width: parent.width
                            color: Theme.mu
                            font.pixelSize: 13
                            wrapMode: Text.WordWrap
                            text: {
                                var it = insp.item
                                if (!it) return ""
                                if (it.type === "key" && !it.app)
                                    return (it.label || it.icon || "") + " · " + (it.send ? app.tt("atajo") + " " + it.send : app.tt("ejecuta") + " " + (it.run || ""))
                                if (it.type === "toggle") return app.meta.toggles[it.what] || ""
                                return ""
                            }
                        }
                        Flow {
                            width: parent.width
                            spacing: 6
                            Btn { icon: "arrow-left"; Accessible.name: app.tt("Mover a la izquierda"); onClicked: page.stage.moveSelected(-1) }
                            Btn { icon: "arrow-right"; Accessible.name: app.tt("Mover a la derecha"); onClicked: page.stage.moveSelected(1) }
                            Btn {
                                visible: insp.item !== null && (insp.item.type === "key" || insp.item.type === "toggle") && !insp.item.app
                                text: app.tt("Editar")
                                onClicked: {
                                    var list = page.stage.arr(page.stage.sel.list), at = page.stage.sel.index
                                    app.editItem(list[at], (item) => {
                                        var old = list[at], merged = {}, edited = ["label", "icon", "send", "run", "what", "app"]
                                        for (var k in old) if (edited.indexOf(k) < 0) merged[k] = old[k]
                                        list[at] = Object.assign(merged, item)
                                        app.bump()
                                    })
                                }
                            }
                            Btn { icon: "x"; danger: true; text: app.tt("Quitar"); onClicked: page.stage.removeSelected() }
                        }
                        Column {
                            width: parent.width
                            StepRow {
                                title: app.tt("Columna")
                                value: { app.rev; var c = page.stage.selectedCell(); return c ? c.col + 1 : 1 }
                                from: 1; to: Theme.gridCols
                                onMoved: (v) => { if (!page.stage.setPlace(v - 1, page.stage.selectedCell().span)) app.bump() }
                            }
                            StepRow {
                                last: true
                                title: app.tt("Ancho (columnas)")
                                value: { app.rev; var c = page.stage.selectedCell(); return c ? c.span : 1 }
                                from: 1; to: Theme.gridCols
                                onMoved: (v) => { var c = page.stage.selectedCell(); if (!page.stage.setPlace(c.col, v)) app.bump() }
                            }
                        }
                        Column {
                            visible: insp.item !== null && insp.item.type === "controls"
                            width: parent.width
                            Repeater {
                                model: [["volume", "Mostrar el control de volumen"], ["brightness", "Mostrar el control de brillo"], ["keyboard", "Mostrar el control de luz del teclado"]]
                                SwitchRow {
                                    title: app.tt(modelData[1])
                                    checked: app.get(page.stage.st.layout.controls, "items", []).indexOf(modelData[0]) >= 0
                                    onToggled: (v) => {
                                        var items = page.stage.st.layout.controls.items, at = items.indexOf(modelData[0])
                                        if (v && at < 0) items.push(modelData[0])
                                        else if (!v && at >= 0) {
                                            if (items.length === 1) { app.bump(); app.toast(app.tt("Deje al menos un control.")); return }
                                            items.splice(at, 1)
                                        }
                                        app.bump()
                                    }
                                }
                            }
                            StepRow {
                                title: app.tt("Ancho del panel (px, 0 = toda la zona de app)")
                                value: app.get(page.stage.st.layout.controls, "width_px", 0)
                                from: 0; to: 2000; step: 10
                                onMoved: (v) => { page.stage.st.layout.controls.width_px = v; app.bump() }
                            }
                            StepRow {
                                last: true
                                title: app.tt("Se cierra tras (ms sin tocar)")
                                value: app.get(page.stage.st.layout.controls, "timeout_ms", 3000)
                                from: 1000; to: 30000; step: 500
                                onMoved: (v) => { page.stage.st.layout.controls.timeout_ms = v; app.bump() }
                            }
                        }
                    }

            }
        }
    }
}
