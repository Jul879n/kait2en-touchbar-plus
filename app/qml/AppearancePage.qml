// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick

// Theme gallery, the editor of your own themes, icon colors and animations.
PageColumn {
    id: page
    property var app
    property var stage
    maxWidth: 4000
    side: 0
    readonly property var cfg: app.st.config
    readonly property string theme: app.get(cfg, "theme", "dms")
    readonly property var look: Theme.look(theme, app.meta.dms, app.meta.themes)
    readonly property var ownTheme: (app.meta.themes || []).find((t) => t.name === theme) || null
    readonly property var draft: editor.open && editor.mode !== "rename" ? editor.draft : null

    Connections {
        target: page.app
        function onThemeRequested(mode, theme) {
            editor.show(mode, theme)
            page.contentY = 0
        }
        // A theme that went away cannot stay open in the editor.
        function onThemeRemoved(name) { if (editor.old === name) editor.open = false }
    }

    ThemeEditor { id: editor; app: page.app }

    Card {
        title: app.tt("Temas")
        Flow {
            id: gallery
            width: parent.width
            spacing: 10
            Repeater {
                model: [["dms", "DMS"], ["macos", "macOS"], ["vivid", "Vívido"], ["classic", "Clásico"]]
                       .concat((app.meta.themes || []).map((t) => [t.name, ""]))
                ThemeCard {
                    width: (gallery.width - 30) / 4
                    text: modelData[1] ? app.tt(modelData[1]) : modelData[0]
                    look: Theme.look(modelData[0], app.meta.dms, app.meta.themes)
                    plain: app.get(page.cfg, "key_color", "#dce6ff")
                    fullColor: app.get(page.cfg, "icon_color", "mono") === "full"
                    checked: page.theme === modelData[0]
                    onClicked: { page.cfg.theme = modelData[0]; app.bump() }
                }
            }
        }
        Item { width: 1; height: 8 }
        Text {
            visible: page.theme === "dms" && page.look === null
            width: parent.width
            wrapMode: Text.WordWrap
            color: Theme.mu
            font.pixelSize: 13
            bottomPadding: 8
            text: app.tt("No se encontraron los colores de DMS: se ve como Clásico.")
        }
        Flow {
            width: parent.width
            spacing: 8
            bottomPadding: 4
            Btn { icon: "plus"; text: app.tt("Nuevo tema"); onClicked: app.themeDialog("new", null) }
            Btn { visible: page.ownTheme !== null; icon: "text-cursor-input"; text: app.tt("Editar"); onClicked: app.themeDialog("edit", page.ownTheme) }
            Btn { visible: page.ownTheme !== null; icon: "copy"; text: app.tt("Duplicar"); onClicked: app.duplicateTheme(page.ownTheme) }
            Btn { visible: page.ownTheme !== null; text: app.tt("Renombrar"); onClicked: app.themeDialog("rename", page.ownTheme) }
            Btn {
                visible: page.ownTheme !== null
                danger: true
                icon: "x"
                text: app.tt("Eliminar")
                onClicked: {
                    var name = page.ownTheme.name
                    app.confirm(app.tt("¿Eliminar el tema?"), app.tt("Se borra el archivo del tema. Si está en uso, la barra pasa a Clásico."),
                                app.tt("Eliminar"), () => app.themeAction({ action: "delete", name: name }))
                }
            }
        }
    }

    Card {
        title: app.tt("Íconos")
        Text {
            visible: page.look !== null
            width: parent.width
            wrapMode: Text.WordWrap
            color: Theme.mu
            font.pixelSize: 13
            text: app.tt("El tema elegido define los colores de los íconos. Use Clásico para elegirlos.")
        }
        ChoiceRow {
            visible: page.look === null
            last: app.get(page.cfg, "icon_color", "mono") === "full"
            title: app.tt("Estilo de color")
            options: [app.tt("Monocromo"), app.tt("Color completo")]
            index: app.get(page.cfg, "icon_color", "mono") === "full" ? 1 : 0
            onPicked: (i) => { page.cfg.icon_color = i ? "full" : "mono"; app.bump() }
        }
        RowBase {
            id: colorRow
            // Only the classic look in one color takes it; the themes bring their own.
            last: true
            visible: page.look === null && app.get(page.cfg, "icon_color", "mono") !== "full"
            title: app.tt("Color de los íconos")
            property string hex: app.get(page.cfg, "key_color", "#dce6ff")
            Row {
                spacing: 10
                Rectangle {
                    width: 34; height: 34; radius: 8
                    color: /^#[0-9a-fA-F]{6}$/.test(colorRow.hex) ? colorRow.hex : "transparent"
                    border.width: 1; border.color: Theme.line2
                }
                Input {
                    fieldWidth: 120
                    text: colorRow.hex
                    label: colorRow.title
                    invalid: !/^#[0-9a-fA-F]{6}$/.test(text)
                    onEdited: (v) => {
                        if (/^#[0-9a-fA-F]{6}$/.test(v)) {
                            page.cfg.key_color = v.toLowerCase()
                            app.bump()
                        }
                    }
                }
            }
        }
    }

    Card {
        title: app.tt("Animaciones")
        SwitchRow {
            title: app.tt("Animaciones")
            subtitle: app.tt("Efectos breves al cambiar o tocar algo en la barra.")
            checked: !!app.get(page.cfg, "animations", true)
            onToggled: (v) => { page.cfg.animations = v; app.bump() }
        }
        SwitchRow {
            last: true
            title: app.tt("Isla de actividades")
            subtitle: app.tt("Muestra en la barra lo que está en curso.")
            checked: !!app.get(page.cfg, "island", true)
            onToggled: (v) => { page.cfg.island = v; app.bump() }
        }
    }
}
