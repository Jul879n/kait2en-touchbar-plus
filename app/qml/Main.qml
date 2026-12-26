// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import QtQuick.Window

Window {
    id: root
    width: 1100
    height: 820
    minimumWidth: 900
    minimumHeight: 660
    visible: true
    color: Theme.bg
    title: tt("Touch Bar Plus")

    property var st: ({ config: {}, layout: { strip: [], "default": [], profile: [], controls: { items: [] }, emoji: { favorites: [] }, clock: {}, weather: {}, pomodoro: {}, now_playing: {} }, keys: [], suggest_langs: "" })
    property var meta: ({ types: {}, toggles: {}, icons: [] })
    property int rev: 0
    property int page: 0
    property bool ready: false
    property string savedState: ""     // st as it is on disk
    property bool dirty: false
    readonly property bool modalOpen: iconPicker.open || appPicker.open || itemDialog.open
        || profileDialog.open || restoreDialog.open || confirmDialog.open
    readonly property var sections: [
        ["Barra", "move-horizontal"], ["Apps", "app-window"], ["Apariencia", "sun-moon"], ["Teclas", "keyboard"],
        ["Widgets", "layout-grid"], ["General", "sliders-horizontal"], ["Touch ID", "fingerprint"]
    ]
    signal themeRequested(string mode, var theme)
    signal themeRemoved(string name)
    signal profileAdded(int index)

    function tt(text) { return backend.tr(text) }
    function bump() { rev++ }
    // [existing ids, active]; empty outside Hyprland, which keeps the sample.
    function setWorkspaces(found) {
        if (!found || !found[0].length)
            return
        if (String(found[0]) !== String(Theme.workspaces))
            Theme.workspaces = found[0]
        Theme.activeWorkspace = found[1]
    }
    function get(object, key, fallback) {
        rev
        return object && object[key] !== undefined ? object[key] : fallback
    }
    function load(json) {
        var data = JSON.parse(json)
        st = data.state
        meta = data.meta
        savedState = JSON.stringify(st)
        dirty = false
        setWorkspaces(meta.workspaces)
        rev++
        ready = false
        ready = true
        if (data.problem)
            toast(data.problem)
    }
    function toast(text) {
        toastText.text = text
        toastTimer.restart()
        toastBox.shown = true
    }
    function save() {
        var body = JSON.stringify(st)
        var problem = backend.save(body)
        // Warnings start with "Saved, but": the files were written.
        if (problem === "" || problem.indexOf(tt("Guardado, pero el servicio no se reinició: ")) >= 0
                || problem.indexOf(tt("Guardado, pero no se cambió el diccionario de sugerencias: ")) >= 0) {
            savedState = body
            dirty = false
        }
        toast(problem !== "" ? problem : tt("Guardado y aplicado."))
    }
    function pickIcon(cb) { iconPicker.show(cb) }
    function pickApp(cb) { appPicker.show(cb) }
    function editItem(item, cb, keysOnly, noIcon) { itemDialog.show(item, cb, keysOnly, noIcon) }
    function confirm(title, message, confirmText, cb) {
        confirmDialog.title = title
        confirmDialog.message = message
        confirmDialog.confirmText = confirmText
        confirmDialog.action = cb
        confirmDialog.open = true
    }
    function newProfile() { profileDialog.show() }
    function themeDialog(mode, theme) { page = 2; themeRequested(mode, theme) }
    // Returns the error text, "" when done. The selected theme follows a rename or delete.
    function themeAction(request) {
        var answer = JSON.parse(backend.themeAction(JSON.stringify(request)))
        if (answer.error) {
            toast(answer.error)
            return answer.error
        }
        meta = Object.assign({}, meta, { themes: answer.themes })
        // A rename or delete of the theme in use was already written to config.toml.
        var saved = JSON.parse(savedState)
        if (saved.config.theme === (request.action === "delete" ? request.name : request.old)) {
            saved.config.theme = request.action === "delete" ? "classic" : request.name
            savedState = JSON.stringify(saved)
        }
        if (request.action === "delete")
            themeRemoved(request.name)
        if (request.action === "delete" && st.config.theme === request.name)
            st.config.theme = "classic"
        else if (request.action === "save" && (!request.old || st.config.theme === request.old))
            st.config.theme = request.name
        bump()
        if (answer.warning)
            toast(answer.warning)
        else if (request.action === "save")
            toast(tt(request.old ? "Tema guardado." : "Tema creado. Guarde y aplique para usarlo."))
        return ""
    }
    function duplicateTheme(theme) {
        var taken = (meta.themes || []).map((t) => t.name), name = theme.name + "-2"
        for (var n = 3; taken.indexOf(name) >= 0; n++)
            name = theme.name + "-" + n
        themeAction({ action: "save", name: name, theme: theme })
    }
    Component.onCompleted: load(backend.load())

    // The preview follows the workspaces while it is on screen.
    Timer {
        interval: 2000
        repeat: true
        running: root.ready && root.page <= 2 && root.visibility !== Window.Hidden && root.visibility !== Window.Minimized
        onTriggered: root.setWorkspaces(JSON.parse(backend.workspaces()))
    }

    Shortcut { sequence: "Ctrl+S"; onActivated: root.save() }

    // Edits mutate st in place, so compare what it would save.
    Timer {
        interval: 300
        repeat: true
        running: root.ready
        onTriggered: root.dirty = JSON.stringify(root.st) !== root.savedState
    }

    // ---- side navigation ---------------------------------------------------
    Rectangle {
        id: side
        enabled: !root.modalOpen
        width: 92
        height: parent.height
        color: Theme.s1
        Image {
            id: logo
            anchors.horizontalCenter: parent.horizontalCenter
            y: 14
            width: 44
            height: 44
            sourceSize: Qt.size(88, 88)
            source: Qt.resolvedUrl("../org.kait2en.TouchbarPlus.svg")
            Accessible.role: Accessible.Graphic
            Accessible.name: root.tt("Touch Bar Plus")
        }
        Column {
            anchors.top: logo.bottom
            anchors.topMargin: 14
            anchors.horizontalCenter: parent.horizontalCenter
            spacing: 6
            Repeater {
                model: root.sections
                NavItem {
                    text: root.tt(modelData[0])
                    icon: modelData[1]
                    checked: root.page === index
                    onClicked: root.page = index
                    Shortcut { sequence: "Ctrl+" + (index + 1); enabled: !root.modalOpen; onActivated: root.page = index }
                }
            }
        }
    }

    // ---- header: section title and the save actions ------------------------
    Item {
        id: header
        enabled: !root.modalOpen
        anchors.left: side.right
        anchors.right: parent.right
        height: 64
        Text {
            x: 20
            anchors.verticalCenter: parent.verticalCenter
            text: root.tt(root.sections[root.page][0])
            color: Theme.tx
            font.pixelSize: 22
            font.weight: Font.DemiBold
            Accessible.role: Accessible.Heading
            Accessible.name: text
        }
        Row {
            anchors.right: parent.right
            anchors.rightMargin: 16
            anchors.verticalCenter: parent.verticalCenter
            spacing: 10
            Row {
                anchors.verticalCenter: parent.verticalCenter
                spacing: 7
                rightPadding: 6
                Rectangle { visible: root.dirty; width: 8; height: 8; radius: 4; color: "#ffc83d"; anchors.verticalCenter: parent.verticalCenter }
                Icon { visible: !root.dirty; name: "check"; size: 16; tint: Theme.mu; anchors.verticalCenter: parent.verticalCenter }
                Text {
                    text: root.tt(root.dirty ? "Cambios sin guardar" : "Sin cambios pendientes")
                    color: root.dirty ? Theme.tx : Theme.mu
                    font.pixelSize: 13
                    anchors.verticalCenter: parent.verticalCenter
                    Accessible.role: Accessible.StaticText
                    Accessible.name: text
                }
            }
            Btn { icon: "undo-2"; text: root.tt("Restaurar"); onClicked: restoreDialog.open = true }
            Btn { kind: "primary"; icon: "save"; text: root.tt("Guardar y aplicar"); onClicked: root.save() }
        }
    }

    // ---- preview and pages --------------------------------------------------
    Item {
        id: body
        enabled: !root.modalOpen
        anchors.left: side.right
        anchors.right: parent.right
        anchors.top: header.bottom
        anchors.bottom: parent.bottom
        anchors.leftMargin: 16
        anchors.rightMargin: 16
        Loader {
            anchors.fill: parent
            active: root.ready
            sourceComponent: Item {
                BarStage {
                    id: stage
                    app: root
                    width: parent.width
                    visible: root.page <= 2
                    editing: root.page === 0
                    showTabs: root.page === 0
                    showControls: root.page === 2 || (root.page === 0 && !!(sel && selected() && selected().type === "controls"))
                    previewTheme: root.page === 2 ? appearance.draft : null
                }
                Connections {
                    target: root
                    function onProfileAdded(index) { stage.openProfile(index) }
                }
                Item {
                    anchors.fill: parent
                    anchors.topMargin: stage.visible ? stage.height + 14 : 0
                    BarPage { anchors.fill: parent; anchors.bottomMargin: 16; app: root; stage: stage; visible: root.page === 0 }
                    AppsPage { anchors.fill: parent; app: root; stage: stage; visible: root.page === 1 }
                    AppearancePage { id: appearance; anchors.fill: parent; app: root; stage: stage; visible: root.page === 2 }
                    KeysPage { anchors.fill: parent; app: root; visible: root.page === 3 }
                    WidgetsPage { anchors.fill: parent; app: root; visible: root.page === 4 }
                    GeneralPage { anchors.fill: parent; app: root; visible: root.page === 5 }
                    TouchIdPage { anchors.fill: parent; app: root; visible: root.page === 6 }
                }
            }
        }
    }

    // ---- dialogs -----------------------------------------------------------
    IconPicker { id: iconPicker; app: root }
    AppPicker { id: appPicker; app: root }
    ItemDialog { id: itemDialog; app: root }
    ProfileDialog {
        id: profileDialog
        app: root
        onChosen: (name) => {
            root.st.layout.profile.push({ name: name, apps: [], items: [{ type: "playback" }, { type: "controls" }] })
            root.bump()
            root.profileAdded(root.st.layout.profile.length - 1)
            root.toast(root.tt("Perfil agregado."))
        }
    }
    ConfirmDialog {
        id: restoreDialog
        app: root
        title: root.tt("¿Restaurar valores por defecto?")
        message: root.tt("Se reemplazan la configuración y la disposición actuales.")
        confirmText: root.tt("Restaurar")
        danger: true
        onConfirmed: { root.load(backend.restore()); root.toast(root.tt("Valores restaurados.")) }
    }

    ConfirmDialog {
        id: confirmDialog
        property var action: null
        app: root
        danger: true
        onConfirmed: { if (action) action() }
    }

    // ---- drag ghost and toast ----------------------------------------------
    Rectangle {
        id: ghost
        visible: Dnd.active
        z: 200
        x: Dnd.gx - width / 2
        y: Dnd.gy - height / 2
        width: ghostRow.implicitWidth + 24
        height: 40
        radius: 10
        color: "#e612151c"
        border.width: 2
        border.color: Theme.ac
        Row {
            id: ghostRow
            anchors.centerIn: parent
            spacing: 8
            Icon { visible: Dnd.icon !== ""; anchors.verticalCenter: parent.verticalCenter; name: Dnd.icon; size: 20; tint: Dnd.tint }
            Text { anchors.verticalCenter: parent.verticalCenter; text: Dnd.label; color: Theme.tx; font.pixelSize: 13 }
        }
    }
    Rectangle {
        id: toastBox
        property bool shown: false
        z: 300
        anchors.horizontalCenter: parent.horizontalCenter
        y: parent.height - (shown ? height + 24 : 0)
        width: Math.min(parent.width - 48, Math.max(220, toastText.implicitWidth + 40))
        height: Math.max(44, toastText.contentHeight + 24)
        radius: 12
        color: Theme.s2
        border.width: 1
        border.color: Theme.line2
        opacity: shown ? 1 : 0
        visible: opacity > 0
        Behavior on y { NumberAnimation { duration: 180; easing.type: Easing.OutCubic } }
        Behavior on opacity { NumberAnimation { duration: 180 } }
        Text {
            id: toastText
            anchors.centerIn: parent
            width: parent.width - 32
            horizontalAlignment: Text.AlignHCenter
            wrapMode: Text.WordWrap
            maximumLineCount: 4
            elide: Text.ElideRight
            color: Theme.tx
            font.pixelSize: 14
        }
        Timer { id: toastTimer; interval: 3500; onTriggered: toastBox.shown = false }
    }
}
