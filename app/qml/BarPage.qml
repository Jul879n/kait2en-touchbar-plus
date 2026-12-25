// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick

// The bar drawn large on a 24-column grid: pick a profile, drag items to
// reorder or drop them from the palette, edit the selected one on the right.
Item {
    id: page
    property var app
    property var zone: "default"        // "default" or the profile index
    property var sel: null              // { list: "zone" | "strip", index }
    property int tabsRev: 0
    property var indicator: null        // where a drop would land: { list, col, span, ok }

    readonly property var st: app.st
    readonly property int gap: 8
    readonly property bool fullColor: app.get(st.config, "icon_color", "mono") === "full"
    readonly property string theme: app.get(st.config, "theme", "dms")
    readonly property var look: Theme.look(theme, app.meta.dms)
    property string query: ""
    readonly property bool emptyZone: !grid.cells.some((c) => c.list === "zone")

    function plain(text) { return text.normalize("NFD").replace(/[\u0300-\u036f]/g, "").toLowerCase() }
    // The palette by category, filtered by the search text.
    function paletteGroups(filter) {
        var types = app.meta.types, toggles = app.meta.toggles, k
        var groups = [
            ["Controles", ["controls", "brightness", "keyboard_light", "volume", "screenshot"]],
            ["Multimedia", ["playback", "now_playing"]],
            ["Información", ["clock", "weather", "battery", "cpu", "memory", "temperature", "fan", "network", "next_event", "pomodoro"]],
            ["Interruptores", []],
            ["Apps y escritorios", ["workspaces", "apps", "windows", "emoji"]],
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

    function arr(list) {
        app.rev
        if (list === "strip")
            return st.layout.strip
        if (zone === "default")
            return st.layout["default"]
        var p = st.layout.profile[zone]
        if (!p.items)
            p.items = []
        return p.items
    }

    function spanOf(item) { return Theme.colsOf(item) }
    // Workspaces open the row wherever they are listed, so their column means nothing.
    function isLead(item) { return item.type === "workspaces" }

    // Where each item of a list sits, like the daemon: the item's column, else right after the previous one.
    function placeList(items, first) {
        var cursor = first, places = []
        for (var i = 0; i < items.length; i++) {
            var span = spanOf(items[i])
            var at = items[i].col ? Math.max(items[i].col - 1, cursor) : cursor
            places.push({ col: at, span: span })
            cursor = at + span
        }
        return { places: places, end: cursor }
    }
    // Like the daemon: workspaces open the row, their strip stays flush right
    // and they give up cells before the grid grows past its columns.
    function layoutAll() {
        var want = 0, all = arr("zone").concat(arr("strip"))
        for (var i = 0; i < all.length; i++) if (isLead(all[i])) want += spanOf(all[i])
        var g = layoutWith(want)
        while (g.columns > Theme.gridCols && g.lead > 1) g = layoutWith(g.lead - 1)
        return g
    }
    function layoutWith(lead) {
        var z = arr("zone"), s = arr("strip"), total = 0, i
        var rest = s.filter(it => !isLead(it))
        for (i = 0; i < rest.length; i++) total += spanOf(rest[i])
        var zp = placeList(z.filter(it => !isLead(it)), lead)
        var fixed = st.layout.strip_col ? st.layout.strip_col - 1 : -1
        var sp = placeList(rest, Math.max(fixed >= 0 ? fixed : Theme.gridCols - total, zp.end))
        var shift = rest.length && rest.length < s.length ? Math.max(0, Math.max(Theme.gridCols, zp.end, sp.end) - sp.end) : 0
        sp.places.forEach(p => p.col += shift)
        sp.end += shift
        if (fixed >= 0) fixed += shift
        var divider = fixed >= 0 ? Math.max(fixed, zp.end) : (rest.length ? sp.places[0].col : Math.max(Theme.gridCols, zp.end))
        var leadAt = 0
        var placed = (list, items, places) => {
            var next = 0
            return items.map(it => {
                if (!isLead(it)) return places[next++]
                var at = { col: leadAt, span: Math.min(spanOf(it), lead - leadAt) }
                leadAt += at.span
                return at
            })
        }
        var zAt = placed("zone", z, zp.places), sAt = placed("strip", s, sp.places)
        var cells = []
        for (i = 0; i < z.length; i++) cells.push({ item: z[i], list: "zone", index: i, col: zAt[i].col, span: zAt[i].span })
        for (i = 0; i < s.length; i++) cells.push({ item: s[i], list: "strip", index: i, col: sAt[i].col, span: sAt[i].span })
        return { cells: cells, columns: Math.max(Theme.gridCols, zp.end, sp.end), divider: divider, zoneEnd: zp.end, stripFixed: fixed >= 0, lead: lead, shift: shift }
    }
    readonly property var grid: { app.rev; zone; return layoutAll() }
    readonly property int columns: grid.columns
    readonly property int divider: grid.divider
    readonly property real colW: (track.width - gap * (columns - 1)) / columns
    function colX(col) { return col * (colW + gap) }
    function spanW(span) { return span * colW + (span - 1) * gap }

    // Writes every item's column and width, so later edits can't shift the others.
    function materialize() {
        var g = layoutAll(), i, over = false
        for (i = 0; i < g.cells.length; i++)
            if (g.cells[i].col + g.cells[i].span > Theme.gridCols) over = true
        if (over) {
            // Past the last column the daemon rejects the file: pack each list to the left.
            var ends = { zone: 0, strip: 0 }
            for (i = 0; i < g.cells.length; i++) {
                var c = g.cells[i]
                c.col = Math.max(c.col, ends[c.list])
                if (c.col + c.span > Theme.gridCols) c.col = Theme.gridCols - c.span
                ends[c.list] = c.col + c.span
            }
            app.toast(app.tt("Se reacomodaron elementos para caber en 24 columnas."))
        }
        for (i = 0; i < g.cells.length; i++) {
            if (isLead(g.cells[i].item)) continue
            g.cells[i].item.col = g.cells[i].col + 1
            g.cells[i].item.span = g.cells[i].span
        }
        // The columns written above are the shifted ones: the strip start moves with them.
        if (g.shift && st.layout.strip_col) st.layout.strip_col += g.shift
    }
    function sortLists() {
        var by = (a, b) => (a.col || 0) - (b.col || 0)
        arr("zone").sort(by)
        arr("strip").sort(by)
    }
    // Columns an item may take: free of other items and inside the grid.
    function region(list) { return list === "zone" ? { lo: 0, hi: grid.divider } : { lo: grid.stripFixed ? grid.divider : grid.zoneEnd, hi: columns } }
    function fits(col, span, skip, list) {
        var r = region(list)
        if (col < r.lo || col + span > r.hi) return false
        var cells = grid.cells
        for (var i = 0; i < cells.length; i++) {
            if (skip && cells[i].list === skip.list && cells[i].index === skip.index) continue
            if (col < cells[i].col + cells[i].span && cells[i].col < col + span) return false
        }
        return true
    }
    // The valid column nearest to `col`, or -1.
    function nearest(col, span, skip, list) {
        for (var d = 0; d < columns; d++) {
            if (fits(col - d, span, skip, list)) return col - d
            if (d > 0 && fits(col + d, span, skip, list)) return col + d
        }
        return -1
    }

    function openProfile(index) { zone = index; sel = null; tabsRev++ }
    // A profile with the keys of a kind of app, trimmed to the app zone: desktop actions go first.
    function addProfile(name, apps, keys) {
        var onStrip = st.layout.strip.map((i) => i.type)
        var items = keys.concat([{ type: "playback" }, { type: "controls" }]).filter((i) => i.type === "key" || onStrip.indexOf(i.type) < 0)
        var room = grid.divider - grid.lead, dropped = 0
        var width = () => items.reduce((sum, i) => sum + spanOf(i), 0)
        while (items.length > 1 && width() > room) {
            var at = items.findIndex((i) => i.type === "playback")
            for (var i = items.length - 1; i >= 0; i--) if (items[i].run) { at = i; break }
            if (at < 0) at = items.length - 1
            items.splice(at, 1)
            dropped++
        }
        var taken = st.layout.profile.map((p) => p.name), unique = name
        for (var n = 2; taken.indexOf(unique) >= 0; n++) unique = name + " " + n
        st.layout.profile.push({ name: unique, apps: apps, items: items })
        app.bump()
        openProfile(st.layout.profile.length - 1)
        app.toast(dropped ? app.tt("Se omitieron botones que no cabían: ") + dropped : app.tt("Perfil agregado."))
    }

    function selected() {
        if (!sel) return null
        var list = arr(sel.list)
        return sel.index < list.length ? list[sel.index] : null
    }
    function selectedCell() {
        if (!sel) return null
        var cells = grid.cells
        for (var i = 0; i < cells.length; i++)
            if (cells[i].list === sel.list && cells[i].index === sel.index) return cells[i]
        return null
    }
    function labelOf(item) {
        if (item.app) return item.app
        return app.meta.types[item.type] || item.type
    }
    function select(list, index) { sel = { list: list, index: index } }
    function selectItem(item) {
        sortLists()
        var z = arr("zone"), s = arr("strip")
        if (z.indexOf(item) >= 0) select("zone", z.indexOf(item))
        else if (s.indexOf(item) >= 0) select("strip", s.indexOf(item))
    }

    // Puts `item` on the grid at `col` (0-based) with `span` columns, in `list`.
    function place(item, list, col, span, from) {
        materialize()
        if (from) arr(from.list).splice(from.index, 1)
        if (isLead(item)) delete item.col
        else { item.col = col + 1; item.span = span }
        arr(list).push(item)
        sortLists()
        selectItem(item)
        app.bump()
    }

    function addItem(item) {
        if (isLead(item)) {  // needs no free columns where it is listed
            var into = sel && sel.list === "strip" ? "strip" : "zone"
            materialize()
            arr(into).push(item)
            selectItem(item)
            app.bump()
            return
        }
        var span = Theme.colsOf(item), list = sel && sel.list === "strip" ? "strip" : "zone", r = region(list), col = -1
        for (var c = r.lo; c + span <= r.hi; c++) if (fits(c, span, null, list)) { col = c; break }
        if (col < 0) {
            app.toast(app.tt(list === "strip" ? "No hay espacio en el strip: arrastre el divisor a la izquierda o quite un ítem."
                                              : "No hay espacio en la zona de app: quite o achique un ítem, o arrastre el divisor a la derecha."))
            return
        }
        place(item, list, col, span, null)
    }
    function moveSelected(delta) {
        var cell = selectedCell()
        if (!cell) return
        if (!fits(cell.col + delta, cell.span, { list: cell.list, index: cell.index }, cell.list)) return
        var item = arr(cell.list)[cell.index]
        materialize()
        item.col = cell.col + delta + 1
        sortLists()
        selectItem(item)
        app.bump()
    }
    function setPlace(col, span) {
        var cell = selectedCell()
        if (!cell) return false
        var item = arr(cell.list)[cell.index]
        span = Math.max(Theme.minCols(item), span)
        if (!fits(col, span, { list: cell.list, index: cell.index }, cell.list)) { app.toast(app.tt("Esas columnas están ocupadas.")); return false }
        materialize()
        item.col = col + 1
        item.span = span
        sortLists()
        selectItem(item)
        app.bump()
        return true
    }
    // Drops the items of `list` that `keep(place)` rejects; returns how many went.
    function dropWhere(list, keep) {
        var places = placeList(list, 0).places, removed = 0
        for (var i = list.length - 1; i >= 0; i--)
            if (!keep(places[i])) { list.splice(i, 1); removed++ }
        return removed
    }
    // Moves the divider to `col`; what no longer fits on its side is removed (every profile's zone, and the shared strip).
    function setStripStart(col) {
        col = Math.max(0, Math.min(Theme.gridCols, col))
        if (col === grid.divider) return
        materialize()
        var removed = 0, profiles = st.layout.profile || [], i
        var inZone = (pl) => pl.col + pl.span <= col
        removed += dropWhere(st.layout["default"], inZone)
        for (i = 0; i < profiles.length; i++)
            if (profiles[i].items) removed += dropWhere(profiles[i].items, inZone)
        var strip = st.layout.strip
        for (i = strip.length - 1; i >= 0; i--)
            if (!isLead(strip[i]) && strip[i].col - 1 < col) { strip.splice(i, 1); removed++ }
        if (col >= Theme.gridCols) delete st.layout.strip_col
        else st.layout.strip_col = col + 1
        sel = null
        app.bump()
        if (removed > 0) app.toast(app.tt("Se quitaron ítems que no cabían: ") + removed)
    }
    function removeSelected() {
        if (!sel) return
        materialize()
        arr(sel.list).splice(sel.index, 1)
        sel = null
        app.bump()
    }

    // Where a drop would land: { list, col, span, ok }.
    function dropInfo(px) {
        var data = Dnd.payload
        if (!data) return null
        var item = data.from ? arr(data.from.list)[data.from.index] : data.item
        var span = Theme.colsOf(item), pitch = colW + gap
        var left = px - data.grabX
        var col = Math.max(0, Math.min(columns - span, Math.round(left / pitch)))
        var list = col + span / 2 >= divider ? "strip" : "zone"
        var good = nearest(col, span, data.from ? data.from : null, list)
        return { list: list, col: good >= 0 ? good : col, span: span, ok: good >= 0 }
    }
    function dropAt(gx, gy) {
        var p = track.mapFromItem(null, gx, gy)
        if (p.y < -50 || p.y > track.height + 50 || p.x < -40 || p.x > track.width + 40)
            return null
        return dropInfo(p.x)
    }
    function commit(info) {
        var data = Dnd.payload
        if (data.from) {
            var item = arr(data.from.list)[data.from.index]
            var moved = data.from.list !== info.list
            place(item, info.list, info.col, info.span, data.from)
            if (moved)
                app.toast(app.tt(info.list === "strip" ? "El elemento pasó al control strip." : "El elemento pasó a la zona de la app."))
        } else {
            place(JSON.parse(JSON.stringify(data.item)), info.list, info.col, info.span, null)
        }
    }

    // Dragging the right edge of the selected chip.
    function resizeTo(cell, gx) {
        var p = track.mapFromItem(null, gx, 0)
        var span = Math.round((p.x - colX(cell.col)) / (colW + gap) + 0.5)
        var item = arr(cell.list)[cell.index]
        span = Math.max(Theme.minCols(item), Math.min(columns - cell.col, span))
        if (span === cell.span || !fits(cell.col, span, { list: cell.list, index: cell.index }, cell.list)) return
        materialize()
        item.col = cell.col + 1
        item.span = span
        app.bump()
    }

    Connections {
        target: Dnd
        function onMoved(x, y) { if (page.visible) page.indicator = page.dropAt(x, y) }
        function onCanceled() { page.indicator = null }
        function onDropped(x, y) {
            if (!page.visible) return
            var info = page.dropAt(x, y)
            page.indicator = null
            if (info && info.ok) page.commit(info)
            else app.bump()
        }
    }

    Shortcut { sequence: "Alt+Left"; enabled: page.visible && !app.modalOpen; onActivated: page.moveSelected(-1) }
    Shortcut { sequence: "Alt+Right"; enabled: page.visible && !app.modalOpen; onActivated: page.moveSelected(1) }
    Shortcut { sequence: "Delete"; enabled: page.visible && !app.modalOpen && page.sel !== null; onActivated: page.removeSelected() }
    Shortcut { sequence: "Escape"; enabled: page.visible && !app.modalOpen && page.sel !== null; onActivated: page.sel = null }

    // ---- stage -------------------------------------------------------------
    Rectangle {
        id: stage
        width: parent.width
        height: stageCol.implicitHeight + 52
        gradient: Gradient {
            GradientStop { position: 0; color: "#222a3d" }
            GradientStop { position: 1; color: "#0a0c10" }
        }
        Column {
            id: stageCol
            x: 28
            y: 26
            width: parent.width - 56
            spacing: 14

            Flow {
                width: parent.width
                spacing: 6
                Repeater {
                    model: {
                        page.tabsRev
                        app.rev
                        var out = [{ key: "default", name: app.tt("Predeterminado") }]
                        var profiles = st.layout.profile
                        for (var i = 0; i < profiles.length; i++) out.push({ key: i, name: profiles[i].name })
                        return out
                    }
                    Btn {
                        kind: "tab"
                        text: modelData.name
                        checked: page.zone === modelData.key
                        onClicked: { page.zone = modelData.key; page.sel = null }
                    }
                }
                Btn {
                    kind: "tab"
                    icon: "plus"
                    Accessible.name: app.tt("Agregar perfil")
                    onClicked: app.newProfile()
                }
            }

            Item {
                width: parent.width
                height: 16
                Text { id: zoneLabel; x: 10; text: app.tt("Zona de app · cambia según el perfil"); color: Theme.mu; font.pixelSize: 12 }
                Text {
                    visible: page.divider < page.columns
                    x: Math.max(zoneLabel.x + zoneLabel.width + 16, Math.min(10 + page.colX(page.divider), parent.width - 10 - width))
                    text: app.tt("Strip fijo · igual en todos los perfiles"); color: Theme.mu; font.pixelSize: 12
                }
            }

            Rectangle {
                width: parent.width
                height: 68
                radius: 12
                color: "#000000"
                border.width: 1
                border.color: Theme.line
                Item {
                    id: track
                    x: 10
                    y: 14
                    width: parent.width - 20
                    height: 40

                    Rectangle {
                        visible: page.divider < page.columns
                        x: page.colX(page.divider) - page.gap / 2
                        y: -6; width: track.width + 4 - x; height: 52; radius: 9
                        color: "#0f1a2e"; border.width: 1; border.color: "#1f3a66"
                    }
                    Repeater {
                        model: page.columns
                        Rectangle {
                            visible: !page.emptyZone || Dnd.active || index >= page.divider
                            x: page.colX(index)
                            width: page.colW
                            height: 40
                            radius: 6
                            color: "transparent"
                            border.width: 1
                            border.color: "#15181f"
                        }
                    }
                    Text {
                        visible: page.emptyZone && !Dnd.active && page.divider > page.grid.lead
                        x: page.colX(page.grid.lead)
                        width: page.colX(page.divider) - x - page.gap
                        y: -4
                        height: 48
                        verticalAlignment: Text.AlignVCenter
                        horizontalAlignment: Text.AlignHCenter
                        wrapMode: Text.WordWrap
                        fontSizeMode: Text.Fit
                        minimumPixelSize: 10
                        color: Theme.mu
                        font.pixelSize: 12
                        text: app.tt(page.zone !== "default" ? "Perfil vacío: la zona de app queda en blanco. Arrastre ítems aquí."
                                     : app.get(st.config, "auto_profiles", true) ? "Automática: cambia según la app. Aquí van ítems para apps sin fila propia."
                                     : "Vacía: arrastre aquí ítems de la paleta.")
                    }
                    Repeater {
                        // One delegate per cell, kept alive while the grid changes, so a resize drag is not cut short.
                        model: page.grid.cells.length
                        Chip {
                            readonly property var cell: page.grid.cells[index]
                            x: page.colX(cell.col)
                            width: cell.span * page.colW + (cell.span - 1) * page.gap
                            height: 40
                            app: page.app
                            cols: cell.span
                            item: cell.item
                            label: page.labelOf(cell.item)
                            strip: cell.list === "strip"
                            fullColor: page.fullColor
                            look: page.look
                            selected: page.sel !== null && page.sel.list === cell.list && page.sel.index === cell.index
                            ghost: Dnd.active && Dnd.payload && Dnd.payload.from
                                   && Dnd.payload.from.list === cell.list && Dnd.payload.from.index === cell.index
                            onPressedItem: page.select(cell.list, cell.index)
                            onDragStarted: (x, y) => {
                                Dnd.begin(label, iconName, Theme.iconTint(page.look, iconName, page.fullColor),
                                          { from: { list: cell.list, index: cell.index }, grabX: grabX })
                                Dnd.move(x, y)
                            }
                            onResizeMoved: (x) => page.resizeTo(cell, x)
                            onDragMoved: (x, y) => Dnd.move(x, y)
                            onDragEnded: (x, y) => Dnd.end(x, y)
                        }
                    }
                    Rectangle {
                        x: page.colX(page.divider) - page.gap / 2 - width / 2
                        y: -6; width: 6; height: 52; radius: 3
                        color: dividerArea.containsMouse || dividerArea.pressed || activeFocus ? Theme.ac : Theme.line2
                        activeFocusOnTab: true
                        Accessible.role: Accessible.Slider
                        Accessible.name: app.tt("Divisor entre zona de app y strip")
                        Keys.onLeftPressed: page.setStripStart(page.divider - 1)
                        Keys.onRightPressed: page.setStripStart(page.divider + 1)
                        Rectangle { anchors.fill: parent; anchors.margins: -3; radius: 6; color: "transparent"; border.width: 2; border.color: Theme.ac; visible: parent.activeFocus }
                        MouseArea {
                            id: dividerArea
                            anchors.fill: parent; anchors.margins: -2
                            hoverEnabled: true; preventStealing: true
                            cursorShape: Qt.SplitHCursor
                            onPositionChanged: (m) => { if (pressed) page.setStripStart(Math.round(mapToItem(track, m.x, m.y).x / (page.colW + page.gap))) }
                        }
                    }
                    Rectangle {
                        visible: Dnd.active && page.indicator !== null
                        x: page.indicator ? page.colX(page.indicator.col) : 0
                        y: -4
                        width: page.indicator ? page.spanW(page.indicator.span) : 0
                        height: 48
                        radius: 11
                        color: page.indicator && page.indicator.ok ? "#337aa2ff" : "#33ff6b81"
                        border.width: 2
                        border.color: page.indicator && page.indicator.ok ? Theme.ac : Theme.danger
                        Behavior on x { NumberAnimation { duration: 80; easing.type: Easing.OutCubic } }
                        Behavior on width { NumberAnimation { duration: 80; easing.type: Easing.OutCubic } }
                    }
                }
            }

            Text {
                text: app.tt("Al tocar «Controles»")
                color: Theme.mu
                font.pixelSize: 12
            }
            Rectangle {
                width: parent.width
                height: 68
                radius: 12
                color: "#000000"
                border.width: 1
                border.color: Theme.line
                Row {
                    x: 10
                    anchors.verticalCenter: parent.verticalCenter
                    spacing: 16
                    width: parent.width - 20
                    Chip {
                        width: 52
                        height: 40
                        app: page.app
                        item: ({ type: "controls" })
                        fullColor: page.fullColor
                        look: page.look
                        label: ""
                        enabled: false
                    }
                    Repeater {
                        model: { app.rev; return st.layout.controls.items }
                        Row {
                            readonly property real slot: (parent.width - 52 - 16 * 3) / 3
                            width: slot
                            height: 40
                            spacing: 10
                            readonly property string icn: ({ "volume": "volume-2", "brightness": "sun", "keyboard": "keyboard" })[modelData] || "sliders-horizontal"
                            Icon { anchors.verticalCenter: parent.verticalCenter; name: parent.icn; size: 22; tint: Theme.iconTint(page.look, parent.icn, page.fullColor) }
                            Row {
                                anchors.verticalCenter: parent.verticalCenter
                                spacing: 8
                                Rectangle {
                                    width: 40; height: 32; radius: 8; color: page.look ? page.look.key : Theme.line
                                    Text { anchors.centerIn: parent; text: "−"; color: page.look ? page.look.fg : Theme.glow; font.pixelSize: 18 }
                                }
                                Text { anchors.verticalCenter: parent.verticalCenter; text: "50%"; color: page.look ? page.look.fg : Theme.glow; font.pixelSize: 14 }
                                Rectangle {
                                    width: 40; height: 32; radius: 8; color: page.look ? page.look.key : Theme.line
                                    Text { anchors.centerIn: parent; text: "+"; color: page.look ? page.look.fg : Theme.glow; font.pixelSize: 18 }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // ---- palette + inspector ----------------------------------------------
    Item {
        anchors.top: stage.bottom
        anchors.bottom: parent.bottom
        width: parent.width

        Column {
            id: paletteHead
            x: 24
            y: 18
            width: inspector.x - 48
            spacing: 10
            Heading { text: app.tt("Paleta") }
            Input {
                width: Math.min(parent.width, 360)
                label: app.tt("Buscar en la paleta")
                placeholder: label
                onEdited: (v) => page.query = v
            }
        }

        Scroll {
            id: paletteScroll
            anchors.left: parent.left
            anchors.right: inspector.left
            anchors.top: paletteHead.bottom
            anchors.topMargin: 10
            anchors.bottom: parent.bottom
            Column {
                x: 24
                width: paletteScroll.width - 48
                spacing: 12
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
                        Heading { text: modelData.title }
                        Flow {
                            width: parent.width
                            spacing: 8
                            Repeater {
                                model: modelData.entries
                                Pill {
                                    icon: modelData.icon
                                    text: modelData.text
                                    tint: Theme.tint(modelData.icon, page.fullColor)
                                    onActivated: page.addItem(JSON.parse(JSON.stringify(modelData.item)))
                                    onDragStarted: (x, y) => { Dnd.begin(text, icon, tint, { from: null, item: modelData.item, grabX: (Theme.colsOf(modelData.item) * (page.colW + page.gap) - page.gap) / 2 }); Dnd.move(x, y) }
                                    onDragMoved: (x, y) => Dnd.move(x, y)
                                    onDragEnded: (x, y) => Dnd.end(x, y)
                                }
                            }
                        }
                    }
                }
                Row {
                    spacing: 8
                    Btn { text: app.tt("Tecla personalizada…"); onClicked: app.editItem(null, (item) => page.addItem(item), true) }
                    Btn { text: app.tt("Aplicación…"); onClicked: app.pickApp((id) => page.addItem({ type: "key", app: id })) }
                }
            }
        }

        Rectangle {
            id: inspector
            anchors.right: parent.right
            anchors.top: parent.top
            anchors.bottom: parent.bottom
            anchors.margins: 18
            width: 340
            radius: 14
            color: Theme.s2
            border.width: 1
            border.color: Theme.line

            Scroll {
                anchors.fill: parent
                anchors.margins: 1
                Column {
                    id: insp
                    x: 20
                    y: 20
                    width: inspector.width - 42
                    spacing: 12
                    bottomPadding: 20
                    readonly property var item: { app.rev; page.sel; return page.selected() }
                    readonly property var profile: { app.rev; return page.zone === "default" ? null : st.layout.profile[page.zone] }

                    Heading { text: app.tt("Inspector") }
                    Text {
                        visible: insp.item === null
                        width: parent.width
                        text: app.tt("Elija un ítem de la barra.")
                        color: Theme.mu
                        font.pixelSize: 14
                        wrapMode: Text.WordWrap
                    }
                    Column {
                        visible: insp.item !== null
                        width: parent.width
                        spacing: 12
                        Text {
                            width: parent.width
                            text: insp.item ? page.labelOf(insp.item) : ""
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
                            Btn { icon: "arrow-left"; Accessible.name: app.tt("Mover a la izquierda"); onClicked: page.moveSelected(-1) }
                            Btn { icon: "arrow-right"; Accessible.name: app.tt("Mover a la derecha"); onClicked: page.moveSelected(1) }
                            Btn {
                                visible: insp.item !== null && (insp.item.type === "key" || insp.item.type === "toggle") && !insp.item.app
                                text: app.tt("Editar")
                                onClicked: {
                                    var list = page.arr(page.sel.list), at = page.sel.index
                                    app.editItem(list[at], (item) => {
                                        var old = list[at], merged = {}, edited = ["label", "icon", "send", "run", "what", "app"]
                                        for (var k in old) if (edited.indexOf(k) < 0) merged[k] = old[k]
                                        list[at] = Object.assign(merged, item)
                                        app.bump()
                                    })
                                }
                            }
                            Btn { icon: "x"; danger: true; text: app.tt("Quitar"); onClicked: page.removeSelected() }
                        }
                        Column {
                            width: parent.width
                            StepRow {
                                title: app.tt("Columna")
                                value: { app.rev; var c = page.selectedCell(); return c ? c.col + 1 : 1 }
                                from: 1; to: Theme.gridCols
                                onMoved: (v) => { if (!page.setPlace(v - 1, page.selectedCell().span)) app.bump() }
                            }
                            StepRow {
                                last: true
                                title: app.tt("Ancho (columnas)")
                                value: { app.rev; var c = page.selectedCell(); return c ? c.span : 1 }
                                from: 1; to: Theme.gridCols
                                onMoved: (v) => { var c = page.selectedCell(); if (!page.setPlace(c.col, v)) app.bump() }
                            }
                        }
                        Column {
                            visible: insp.item !== null && insp.item.type === "controls"
                            width: parent.width
                            Repeater {
                                model: [["volume", "Mostrar el control de volumen"], ["brightness", "Mostrar el control de brillo"], ["keyboard", "Mostrar el control de luz del teclado"]]
                                SwitchRow {
                                    title: app.tt(modelData[1])
                                    checked: app.get(st.layout.controls, "items", []).indexOf(modelData[0]) >= 0
                                    onToggled: (v) => {
                                        var items = st.layout.controls.items, at = items.indexOf(modelData[0])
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
                                value: app.get(st.layout.controls, "width_px", 0)
                                from: 0; to: 2000; step: 10
                                onMoved: (v) => { st.layout.controls.width_px = v; app.bump() }
                            }
                            StepRow {
                                last: true
                                title: app.tt("Se cierra tras (ms sin tocar)")
                                value: app.get(st.layout.controls, "timeout_ms", 3000)
                                from: 1000; to: 30000; step: 500
                                onMoved: (v) => { st.layout.controls.timeout_ms = v; app.bump() }
                            }
                        }
                    }

                    Rectangle { width: parent.width; height: 1; color: Theme.line }
                    Heading { text: app.tt("Apariencia") }
                    Row {
                        visible: page.look === null // the other themes set their own icon colors
                        spacing: 6
                        Btn { kind: "tab"; text: app.tt("Monocromo"); checked: !page.fullColor; onClicked: { st.config.icon_color = "mono"; app.bump() } }
                        Btn { kind: "tab"; text: app.tt("Color completo"); checked: page.fullColor; onClicked: { st.config.icon_color = "full"; app.bump() } }
                    }
                    Text { text: app.tt("Tema"); color: Theme.mu; font.pixelSize: 12 }
                    Flow {
                        width: parent.width
                        spacing: 6
                        Repeater {
                            model: [["dms", "DMS"], ["macos", "macOS"], ["vivid", "Vívido"], ["classic", "Clásico"]]
                            Btn {
                                kind: "tab"
                                text: app.tt(modelData[1])
                                checked: app.get(st.config, "theme", "dms") === modelData[0]
                                onClicked: { st.config.theme = modelData[0]; app.bump() }
                            }
                        }
                    }
                    Text {
                        visible: page.theme === "dms" && page.look === null
                        width: parent.width
                        wrapMode: Text.WordWrap
                        color: Theme.mu
                        font.pixelSize: 12
                        text: app.tt("No se encontraron los colores de DMS: se ve como Clásico.")
                    }
                    SwitchRow {
                        last: true
                        title: app.tt("Barra automática")
                        subtitle: app.tt("Cambia según la app enfocada; un perfil propio tiene prioridad.")
                        checked: !!app.get(st.config, "auto_profiles", true)
                        onToggled: (v) => { st.config.auto_profiles = v; app.bump() }
                    }
                    Btn { icon: "app-window"; text: app.tt("Tipos detectados"); onClicked: app.showTypes(page.addProfile, page.openProfile) }

                    Column {
                        visible: insp.profile !== null
                        width: parent.width
                        spacing: 10
                        Rectangle { width: parent.width; height: 1; color: Theme.line }
                        Heading { text: app.tt("Perfil") }
                        Text { text: app.tt("Nombre"); color: Theme.mu; font.pixelSize: 12 }
                        Input {
                            width: parent.width
                            text: insp.profile ? insp.profile.name : ""
                            label: app.tt("Nombre")
                            onEdited: (v) => { if (v.trim() !== "") { insp.profile.name = v; page.tabsRev++ } }
                        }
                        Text { text: app.tt("IDs de app (separados por coma)"); color: Theme.mu; font.pixelSize: 12 }
                        Input {
                            id: appsField
                            width: parent.width
                            text: insp.profile ? (insp.profile.apps || []).join(", ") : ""
                            onEdited: (v) => insp.profile.apps = v.split(",").map((a) => a.trim()).filter((a) => a !== "")
                        }
                        Row {
                            spacing: 8
                            Btn {
                                text: app.tt("Elegir app…")
                                onClicked: app.pickApp((id) => {
                                    var cur = (insp.profile.apps || [])
                                    if (cur.indexOf(id) < 0) cur.push(id)
                                    insp.profile.apps = cur
                                    appsField.text = cur.join(", ")
                                })
                            }
                            Btn {
                                danger: true
                                text: app.tt("Quitar perfil")
                                onClicked: {
                                    var index = page.zone
                                    app.confirm(app.tt("¿Quitar el perfil?"), insp.profile.name, app.tt("Quitar perfil"), () => {
                                        st.layout.profile.splice(index, 1)
                                        page.zone = "default"
                                        page.sel = null
                                        app.bump()
                                    })
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
