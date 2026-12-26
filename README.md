# kait2en-touchbar-plus

> **Fork no oficial** de [KaiT2en-Fedora](https://github.com/kaiT2en/KaiT2en-Fedora), de uso personal y sin relación con el proyecto original.
> **Aviso sobre IA:** este código fue desarrollado con ayuda de IA (Claude, de Anthropic) y revisado y probado por su autor en su propio equipo (MacBook T2). Úselo bajo su responsabilidad.
> Licencia GPL-3.0-or-later; los íconos son de [Lucide](https://lucide.dev) (ISC, ver `daemon/icons/lucide/LICENSE`).

Fork del daemon `t2-touchbar` de KaiT2en (`daemon/`), una extensión de GNOME Shell (`extension/`) y la app
«Touch Bar Plus» (`app/`). Funciona en GNOME y en Hyprland con DankMaterialShell (DMS). El checkout de `/usr/local/src/KaiT2en-Fedora` no se toca.

- Requisitos: KaiT2en ya instalado (`/usr/local/src/KaiT2en-Fedora`: unidad, grupo, udev, `/usr/local/bin/kait2en-touchbar`), `cargo`, `libinput-devel`, `python3-pyqt6`, ImageMagick (`magick`), `gtk-launch` y `notify-send` (en Hyprland, además `wl-copy` y `dms`). `install.sh` comprueba los primeros y avisa de los demás.
- Instalar: `./install.sh` (sin sudo). Quitar: `./uninstall.sh`. Respaldo previo: `./restore.sh backup/<fecha>`.
- Configuración: `~/.config/kait2en-touchbar-plus/{config,layout,keys}.toml`, o la app «Touch Bar Plus».
- Validar sin reiniciar: `~/.local/bin/kait2en-touchbar-plus --check-config`.

## La app de ajustes

| Barra | General |
|---|---|
| ![Barra](docs/capturas/barra.png) | ![General](docs/capturas/general.png) |
| **Widgets** | **Touch ID** |
| ![Widgets](docs/capturas/widgets.png) | ![Touch ID](docs/capturas/touchid.png) |

![Teclas](docs/capturas/teclas.png)

## Hyprland y DMS

Se usa Hyprland cuando existe `HYPRLAND_INSTANCE_SIGNATURE`; si no, el camino de GNOME. En Hyprland:

- Perfiles por app, lista de apps y de ventanas salen del socket de Hyprland, sin la extensión (`install.sh` no la instala).
- No molestar, Luz nocturna y Cafeína se cambian con `dms ipc` y su estado se lee de `~/.local/state/dms/session.json`; reloj, clima, batería y monitores del sistema abren los paneles de DMS.
- Las sugerencias de escritura siguen siendo solo de GNOME.

## Escritorios

El ítem `workspaces` (en la app, «Escritorios»; siempre en el extremo izquierdo) dibuja una celda por cada escritorio existente, del 1 al 10, con el
activo destacado; tocar una cambia a él. Solo en Hyprland: en GNOME no se dibuja.

## Barra automática

Con `auto_profiles = true` (por defecto; en la app, «Barra automática») la fila cambia según las categorías del
`.desktop` de la app enfocada: navegador, terminal, administrador de archivos, editor o IDE, video, y oficina,
gráficos o visor. Suma hasta dos acciones del `.desktop` y deja siempre la reproducción y los controles.
Un perfil de `layout.toml` tiene prioridad sobre la fila automática, y esta sobre la predeterminada.

## Temas

`theme` en `config.toml` (o en la app, «Apariencia» → «Temas»):

- `dms` (por defecto): colores de DMS, leídos de `~/.config/gtk-4.0/dank-colors.css`; sin ese archivo se ve como `classic`.
- `macos`: teclas grises sin contorno e íconos blancos; el color marca solo lo activo.
- `vivid`: íconos a color con fondo tintado, transición entre filas y visualizador de 9 barras.
- `classic`: el aspecto anterior.

Las teclas F y especiales siguen el tema; `key_style` solo aplica con `classic`.

### Temas propios

Cada uno es un archivo `~/.config/kait2en-touchbar-plus/themes/<nombre>.toml`, elegido con `theme = "<nombre>"`
(solo el nombre: letras sin tilde, números, `-`, `_` y `.`; sin rutas). La app los crea desde plantillas
(Grafito, Contorno fino, Cristal, Píldora, Bloques, Ámbar, Rojo nocturno, Nórdico, Drácula, Gruvbox y Sin
teclas), los edita, duplica, renombra y elimina.

```toml
key = "#1f1f23"    # teclas, o el borde con style = "outline"
fg = "#e8e8ec"     # texto e íconos; no puede ser casi negro
active = "#8ab4f8" # lo encendido
danger = "#ff453a" # acciones destructivas
radius = 8         # esquinas, 0 a 30 (opcional)
style = "filled"   # filled, outline (borde completo) o flat (sin teclas); opcional
```

Si el archivo falta o es inválido, la barra se ve como `classic` y lo avisa el registro del servicio;
`--check-config` revisa todos. Los cambios del tema activo se leen solos en menos de un minuto.

## Escritorios

El ítem `workspaces` es un bloque de hasta 4 celdas. Con más escritorios la ventana sigue al activo y se
desplaza arrastrando un dedo sobre el bloque, sin cambiar de escritorio; un toque sin mover sí cambia. Los
chevrones indican que hay más a ese lado.

## Animaciones

`animations = true` (por defecto; en la app, «Animaciones»). Solo al ocurrir algo, con la barra encendida
sin atenuar:

- El destacado del escritorio viaja y se estira como una gota.
- Al cambiar de app, las teclas de la zona de app entran una tras otra.
- Una onda sale del dedo al tocar una tecla.
- Las teclas de volumen, brillo, luz del teclado y batería se llenan según su nivel.

El relleno solo aparece cuando el daemon conoce el nivel: la batería y la luz del teclado siempre; volumen y
brillo tras usar el panel de controles, mantener la tecla o deslizar en la barra oscura. Un toque en esas
teclas lo oculta, porque el paso que aplica el escritorio no se lee de vuelta. Un cambio hecho fuera de la
barra no se ve hasta la próxima lectura. El relleno se mantiene con `animations = false`.

## Modos de energía

`power_mode` en `config.toml`, o General → «Modo de energía» en la app (se aplica con «Guardar y aplicar»).
`"auto"` (por defecto) usa rendimiento al cargar, moderado con batería y ahorro cuando queda
`power_save_percent` (30; de 10 a 80) o menos; sigue los eventos de UPower sin reiniciar. Los otros tres
valores dejan un modo fijo.

| | `performance` | `balanced` | `saver` |
|---|---|---|---|
| Animaciones | todas | líquido y cascada, a la mitad de cuadros | ninguna |
| Transiciones y avisos animados | sí | no (un texto largo no se desplaza) | no |
| Ojos de Hilda | completos | menos cuadros | quietos |
| Visualizador | cada 100 ms | cada 500 ms | oculto, sin avance de la canción |
| Monitores / interruptores | 2 s / 10 s | 4 s / 20 s | detenidos (`--`) / 60 s |
| Isla | completa | completa, sin pulsos | permiso de Claude, batería baja y micrófono |
| Diálogos, sin cambio de foco | cada 2 s | cada 2 s | cada 15 s |
| Brillo | normal | normal | bajo |
| Atenuar / apagar, como máximo | lo configurado | 60 s / 3 min | 30 s / 60 s |

El ahorro se marca con una hoja verde en la tecla de batería (o en la de controles).

## Íconos SVG propios

Deje el SVG en `~/.config/kait2en-touchbar-plus/icons/` y úselo en `layout.toml` o `keys.toml` con
`icon = "nombre.svg"` (solo el nombre del archivo, sin rutas). Se tiñe con el color de ícono del tema según su
transparencia y requiere `magick`. Si falta o no se puede leer, se muestra `label` o el comienzo del nombre.

## Actualizar cuando KaiT2en cambie

    diff -ru /usr/local/src/KaiT2en-Fedora/apps/t2-touchbar daemon

Incorporar a mano lo que corresponda. Si el fork deja de abrir el panel, `./uninstall.sh` devuelve el daemon oficial.

## Escritura con sugerencias

Fuente de entrada IBus typing-booster como segunda fuente (Super+Espacio para alternar):
`gsettings set org.gnome.desktop.input-sources sources "[('xkb', 'us+intl'), ('ibus', 'typing-booster')]"`

## Idiomas

`language = "auto" | "es" | "en"` en `config.toml` fija el idioma de los textos de la barra y de la app
(`auto` sigue `$LANG`). Para otro idioma, agregar una columna en `daemon/src/i18n.rs` y en `EN` de la app.
Los idiomas de las sugerencias de escritura se fijan en la app (General) y se guardan en typing-booster.

## Color completo e íconos de app

`icon_color = "full"` en `config.toml` (o en la app, «Apariencia») dibuja cada ícono Lucide con su color
y los ítems `{ type = "key", app = "org.gnome.Nautilus.desktop" }` con el ícono real de la aplicación
(lanzan `gtk-launch`). Los íconos solo SVG se rasterizan con ImageMagick (`magick`) al primer dibujo.

## Cuadrícula de 24 columnas

La barra es una cuadrícula de 24 columnas. Cada ítem de `layout.toml` admite `col` (1 a 24) y `span` (ancho en
columnas). El `span` mínimo es el número de celdas del ítem (p. ej. `playback` 3, `volume` 4). Un `col` que
solape con el ítem anterior se desplaza a continuación de él. No hay migración desde 12 columnas: un `span`
pensado para 12 ahora ocupa la mitad. Un perfil con `items` vacío deja su zona vacía a propósito.

## Reproducción por ancho

«Canción actual» (`now_playing`) agrega botones según su `span`: 10 columnas, pausa; 14, anterior y siguiente;
18, aleatorio y repetir.

## Botón de apps

El item `apps` abre una fila con las apps abiertas; tocar una enfoca su última ventana. En GNOME requiere la extensión.

## Diálogos de apps

La barra puede mostrar los botones de un diálogo de la app enfocada mediante AT-SPI. En este equipo
`toolkit-accessibility` está en `false` y el diálogo de libadwaita funciona igual (verificado). Si una app no
aparece, `gsettings set org.gnome.desktop.interface toolkit-accessibility true` puede ayudar; es un cambio de
GNOME que corresponde decidir al usuario.

## Touch ID

Seis estilos (`touch_id_style` = A a F) y claves `touch_id_*` (colores, textos, animación, velocidad) en `config.toml`.

## Isla de actividades

La zona derecha del área de app muestra lo que está ocurriendo, una cosa a la vez por prioridad: Claude Code pidiendo permiso, micrófono en uso (tocar silencia), batería baja, copiado o captura, terminado, pomodoro, trabajo en curso, batería cargando (8 s al enchufar), carga alta sostenida y canción. Sin actividad la barra queda como siempre. Un toque expande las que tienen acciones; la de Claude enfoca su ventana y nunca responde permisos. Las tarjetas de aviso ganan teclas de abrir y descartar. Se apaga con `island = false`.

Tareas propias (socket `$XDG_RUNTIME_DIR/kait2en-touchbar-plus.sock`, modo 0600; solo datos para mostrar, nada se ejecuta):

```
kait2en-touchbar-plus --activity start  --id build --state working --label "Compilando" --progress 0
kait2en-touchbar-plus --activity update --id build --progress 60
kait2en-touchbar-plus --activity update --id build --state done
kait2en-touchbar-plus --activity end    --id build
```

Estados: `working`, `ask`, `done`, `error`; `--window 0x…` (dirección de `hyprctl clients`) hace que un toque la enfoque.

Claude Code: copie el bloque `hooks` de `integration/claude-code-settings.json` en `~/.claude/settings.json` (ajuste la ruta del script).

Ítem `{ type = "close_window" }` de `layout.toml`: cierra la ventana activa al mantenerlo 1,5 s; soltar antes cancela (Hyprland).

## Notificaciones

Se muestran en una tarjeta animada. Se leen del bus de sesión y la extensión de GNOME también las reenvía.
Con la pantalla apagada o bloqueada se descartan.

## Pantalla apagada

La barra se apaga cuando la pantalla se apaga o se bloquea. Un toque la enciende por 2 minutos sin otro toque.

## Luz del teclado

`follow_keyboard_backlight = true` atenúa los glifos junto con la luz del teclado (por defecto `false`).

## Perfil Terminal

El perfil «Terminal» de `layout.toml` cubre Ptyxis y Ghostty (`com.mitchellh.ghostty.desktop`).

## Ojos de Hilda

Ítem `hilda` del layout (`{ type = "hilda", span = 4 }`; reemplaza al antiguo `pet` de Trazko). Puerto a Linux de
[hilda-ojos](https://github.com/Jul879n/hilda-ojos): parpadea, mira a los lados, sonríe de vez en cuando (o al
tocarla) y se duerme tras 30 s sin actividad (`org.gnome.Mutter.IdleMonitor`). Sigue el cursor mientras se mueve
con el método `GetPointer` de la extensión de GNOME (hay que cerrar sesión para cargarla); sin ella, solo mira al azar.
Desde unos 290 px de ancho usa el cuadro ancho (5:1). Los cuadros de `daemon/hilda/` salen de `componer.py` de
hilda-ojos, reducidos a 60 px de alto, y van incrustados en el binario.

## Notas de la interfaz D-Bus

- `InsertText` pega el texto y por eso pisa el portapapeles.
- `SelectSuggestion` usa el índice de la página visible.

## Tipos detectados y volcado

Con la barra automática, cada app sin perfil propio recibe los botones de su tipo. «Tipos detectados» (sección Apps) los
muestra y permite crear un perfil a partir de ellos; `kait2en-touchbar-plus --list-app-types` entrega la misma lista.

Para ver exactamente lo que muestra la barra: `systemctl --user kill --kill-whom=main -s USR1 kait2en-touchbar` escribe
`$XDG_RUNTIME_DIR/kait2en-touchbar-plus.png`. Sin `--kill-whom=main` la señal mata las apps lanzadas desde la barra.
