// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick

// Profiles per app and what the automatic bar does for each detected kind of app.
PageColumn {
    id: page
    property var app
    property var stage
    maxWidth: 4000
    side: 0
    property var kinds: []
    property bool supported: true
    readonly property var profile: {
        app.rev; stage.tabsRev
        return stage.zone === "default" ? null : app.st.layout.profile[stage.zone] || null
    }

    function refresh() {
        var out = backend.appTypes()
        supported = out !== ""
        kinds = supported ? JSON.parse(out).filter((k) => k.apps.length > 0) : []
    }
    onVisibleChanged: if (visible) refresh()
    Component.onCompleted: if (visible) refresh()

    function profileOf(id) {
        app.rev
        var profiles = app.st.layout.profile || []
        for (var i = 0; i < profiles.length; i++)
            if ((profiles[i].apps || []).indexOf(id) >= 0) return i
        return -1
    }
    function iconOf(item) {
        return item.icon || ({ "emoji": "smile", "now_playing": "play", "screenshot": "camera" })[item.type] || ""
    }
    function create(name, ids, items) { stage.addProfile(name, ids, JSON.parse(JSON.stringify(items))) }
    function removeProfile() {
        var index = stage.zone
        app.confirm(app.tt("¿Quitar el perfil?"), profile.name, app.tt("Quitar perfil"), () => {
            stage.zone = "default"
            stage.sel = null
            app.st.layout.profile.splice(index, 1)
            stage.tabsRev++
            app.bump()
        })
    }

    Card {
        title: app.tt("Perfiles")
        RowBase {
            title: app.tt("Cada perfil cambia la zona de app cuando su app está enfocada.")
            Btn { kind: "primary"; icon: "plus"; text: app.tt("Agregar perfil"); onClicked: app.newProfile() }
        }
        Item { width: 1; height: 10 }
        Flow {
            width: parent.width
            spacing: 6
            Repeater {
                model: { app.rev; page.stage.tabsRev; return app.st.layout.profile.length + 1 }
                Btn {
                    readonly property var key: index === 0 ? "default" : index - 1
                    kind: "tab"
                    text: {
                        app.rev; page.stage.tabsRev
                        if (index === 0) return app.tt("Predeterminado")
                        var p = app.st.layout.profile[index - 1]
                        return p ? p.name : ""
                    }
                    checked: page.stage.zone === key
                    onClicked: { page.stage.zone = key; page.stage.sel = null }
                }
            }
        }
        Item { width: 1; height: 10 }
        Text {
            visible: page.profile === null
            width: parent.width
            wrapMode: Text.WordWrap
            color: Theme.mu
            font.pixelSize: 13
            text: app.tt("El perfil predeterminado se usa cuando ningún perfil de app coincide.")
        }
        Column {
            visible: page.profile !== null
            width: parent.width
            spacing: 8
            Text { text: app.tt("Nombre"); color: Theme.mu; font.pixelSize: 12 }
            Input {
                width: parent.width
                text: { app.rev; return page.profile ? page.profile.name : "" }
                label: app.tt("Nombre")
                onEdited: (v) => { if (v.trim() !== "") { page.profile.name = v; page.stage.tabsRev++ } }
            }
            Text { text: app.tt("IDs de app (separados por coma)"); color: Theme.mu; font.pixelSize: 12 }
            Input {
                width: parent.width
                text: { app.rev; return page.profile ? (page.profile.apps || []).join(", ") : "" }
                label: app.tt("IDs de app (separados por coma)")
                onEdited: (v) => page.profile.apps = v.split(",").map((a) => a.trim()).filter((a) => a !== "")
            }
            Flow {
                width: parent.width
                spacing: 8
                Btn {
                    text: app.tt("Elegir app…")
                    icon: "app-window"
                    onClicked: app.pickApp((id) => {
                        var cur = (page.profile.apps || []).slice()
                        if (cur.indexOf(id) < 0) cur.push(id)
                        page.profile.apps = cur
                        app.bump()
                    })
                }
                Btn { text: app.tt("Editar en la barra"); icon: "move-horizontal"; onClicked: app.page = 0 }
                Btn { text: app.tt("Quitar perfil"); icon: "x"; danger: true; onClicked: page.removeProfile() }
            }
        }
        Item { width: 1; height: 6 }
        SwitchRow {
            last: true
            title: app.tt("Barra automática")
            subtitle: app.tt("Cambia según la app enfocada; un perfil propio tiene prioridad.")
            checked: !!app.get(app.st.config, "auto_profiles", true)
            onToggled: (v) => { app.st.config.auto_profiles = v; app.bump() }
        }
    }

    Card {
        title: app.tt("Tipos detectados")
        Text {
            width: parent.width
            wrapMode: Text.WordWrap
            color: Theme.mu
            font.pixelSize: 13
            text: app.tt(!page.supported ? "El daemon instalado no puede listar los tipos: ejecute ./install.sh."
                         : page.kinds.length ? "Elija un tipo o una app para crear un perfil propio con esos botones."
                         : "No se detectaron apps instaladas.")
        }
        Repeater {
            model: page.kinds
            Column {
                id: group
                readonly property var entry: modelData
                readonly property string name: app.meta.kinds[modelData.kind] || modelData.kind
                readonly property var free: modelData.apps.filter((a) => page.profileOf(a.id) < 0).map((a) => a.id)
                width: parent.width
                topPadding: 14
                spacing: 8
                Row {
                    spacing: 12
                    Heading { anchors.verticalCenter: parent.verticalCenter; text: group.name; font.pixelSize: 14 }
                    Repeater {
                        model: group.entry.items
                        Icon { anchors.verticalCenter: parent.verticalCenter; name: page.iconOf(modelData); size: 16; tint: Theme.mu }
                    }
                }
                Flow {
                    width: parent.width
                    spacing: 6
                    Btn {
                        visible: group.free.length > 0
                        icon: "plus"
                        text: app.tt("Perfil para el tipo")
                        Accessible.name: text + ": " + group.name
                        onClicked: page.create(group.name, group.free, group.entry.items)
                    }
                    Repeater {
                        model: group.entry.apps
                        Btn {
                            readonly property int profile: page.profileOf(modelData.id)
                            kind: "tab"
                            icon: profile < 0 ? "" : "check"
                            text: modelData.name
                            Accessible.name: modelData.name + (profile < 0 ? "" : ", " + app.tt("con perfil propio"))
                            onClicked: {
                                if (profile < 0) page.create(modelData.name, [modelData.id], group.entry.items.concat(modelData.actions))
                                else page.stage.openProfile(profile)
                                page.contentY = 0
                            }
                        }
                    }
                }
            }
        }
    }
}
