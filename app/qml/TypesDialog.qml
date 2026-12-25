// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick

// What the automatic bar does per kind of app; a kind or an app becomes a profile of its own.
Dialog {
    id: d
    property var app
    property var kinds: []
    property bool supported: true
    property var onCreate: null   // (name, apps, items)
    property var onOpen: null     // (index of a profile)
    title: app.tt("Tipos detectados")
    panelWidth: 640

    function show(create, openProfile) {
        onCreate = create
        onOpen = openProfile
        var out = backend.appTypes()
        supported = out !== ""
        kinds = supported ? JSON.parse(out).filter((k) => k.apps.length > 0) : []
        scroll.contentY = 0
        open = true
    }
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
    function create(name, ids, items) {
        open = false
        onCreate(name, ids, JSON.parse(JSON.stringify(items)))
    }

    Text {
        width: parent.width
        wrapMode: Text.WordWrap
        color: Theme.mu
        font.pixelSize: 13
        text: d.app.tt(!d.supported ? "El daemon instalado no puede listar los tipos: ejecute ./install.sh."
                                    : "Elija un tipo o una app para crear un perfil propio con esos botones.")
    }
    Scroll {
        id: scroll
        width: parent.width
        height: d.supported ? Math.max(120, Math.min(460, d.height - 220)) : 0
        Column {
            width: scroll.width - 12
            spacing: 16
            Repeater {
                model: d.kinds
                Column {
                    id: group
                    readonly property var entry: modelData
                    readonly property string name: d.app.meta.kinds[modelData.kind] || modelData.kind
                    readonly property var free: modelData.apps.filter((a) => d.profileOf(a.id) < 0).map((a) => a.id)
                    x: 4
                    width: parent.width - 8
                    spacing: 8
                    Row {
                        spacing: 12
                        Heading { anchors.verticalCenter: parent.verticalCenter; text: group.name }
                        Repeater {
                            model: group.entry.items
                            Icon { anchors.verticalCenter: parent.verticalCenter; name: d.iconOf(modelData); size: 18; tint: Theme.tx }
                        }
                    }
                    Flow {
                        width: parent.width
                        spacing: 6
                        Btn {
                            visible: group.free.length > 0
                            icon: "plus"
                            text: d.app.tt("Perfil para el tipo")
                            Accessible.name: text + ": " + group.name
                            onClicked: d.create(group.name, group.free, group.entry.items)
                        }
                        Repeater {
                            model: group.entry.apps
                            Btn {
                                readonly property int profile: d.profileOf(modelData.id)
                                kind: "tab"
                                icon: profile < 0 ? "" : "check"
                                text: modelData.name
                                Accessible.name: modelData.name + (profile < 0 ? "" : ", " + d.app.tt("con perfil propio"))
                                onClicked: {
                                    if (profile < 0) d.create(modelData.name, [modelData.id], group.entry.items.concat(modelData.actions))
                                    else { d.open = false; d.onOpen(profile) }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    Btn { anchors.right: parent.right; text: d.app.tt("Cerrar"); onClicked: d.open = false }
}
