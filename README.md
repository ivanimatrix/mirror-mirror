# Cotejo

Comparador de carpetas y archivos, de código abierto y escrito en Rust, inspirado en Beyond Compare.

- Compara carpetas de forma recursiva y archivos línea por línea, lado a lado.
- Funciona con carpetas **locales**, servidores **SFTP** y **FTP**, o con una **rama de git** en solo lectura.
- Muestra la rama actual, los cambios sin confirmar y las demás ramas de los repositorios git; permite cargar otra rama (solo lectura o checkout).
- Copia archivos y carpetas de un lado a otro (nuevos o reemplazando).
- En un archivo, pasa bloques o **líneas seleccionadas** de un lado al otro, con deshacer/rehacer y **deshacer guardado**.
- Vista de archivo con **todo el código** o **solo las diferencias** (con líneas de contexto a tu gusto); las líneas que pasas quedan marcadas en turquesa para ver el resultado.
- **Sesiones**: guarda una comparación (las dos carpetas, locales o remotas, la rama abierta en cada lado y las opciones) y vuelve a abrirla con un clic.
- La contraseña de un servidor, si quieres recordarla, va al **llavero del sistema** junto con la sesión.
- **Pestañas**: la comparación de carpetas es la pestaña base y cada archivo que abres se compara en su propia pestaña, sin perder la lista de carpetas.
- En cada pestaña puedes **cambiar cualquiera de los dos archivos** por otro (local o de un servidor) con «Cambiar archivo».
- **Metadatos y saltos de línea**: tamaño, fecha, permisos, tipo de saltos de línea (LF, CRLF, CR o mixtos), salto final y codificación de cada archivo, con lo que difiere resaltado; puedes convertir o igualar los saltos de línea al guardar.
- **Resaltado de sintaxis** según el tipo de archivo (Rust, Python, JavaScript, C/C++, Java, HTML, CSS, JSON, YAML, Markdown, SQL, shell y muchos más).
- Al elegir una carpeta, su **estructura se lista al instante**, antes de comparar, como en un explorador: las carpetas se **expanden y contraen**.
- **Administrar sitios** (menú superior): guarda servidores SFTP/FTP como en el gestor de sitios de FileZilla y cárgalos en cualquiera de los dos lados con un clic.
- La lista de carpetas distingue con otro color y otro icono los archivos que **solo difieren en metadatos** (fecha o permisos) o **solo en saltos de línea**.
- En la vista de archivo: **Buscar** e **Ir a línea** en cada lado (los dos archivos se desplazan juntos), y los controles de cada archivo están en su propio panel.
- Tema claro y oscuro.

## Descargar

Ve a la sección **Releases** del repositorio y descarga el archivo de tu sistema:

| Sistema | Archivo |
|---|---|
| Linux (x86_64) | `cotejo-<versión>-linux-x86_64.tar.gz` |
| macOS (Apple Silicon: M1, M2…) | `cotejo-<versión>-macos-arm64.tar.gz` |
| macOS (Intel) | `cotejo-<versión>-macos-x86_64.tar.gz` |
| Windows (x86_64) | `cotejo-<versión>-windows-x86_64.zip` |

Cada archivo trae su `.sha256` para verificar la descarga.

### Linux

```bash
tar xzf cotejo-*-linux-x86_64.tar.gz
cd cotejo-*-linux-x86_64
./install.sh          # instala en ~/.local/bin y añade la entrada al menú
```

Requisitos del sistema: GTK 3, libdbus y un servicio de llavero (GNOME Keyring o KWallet) si quieres recordar contraseñas.

```bash
# Manjaro / Arch
sudo pacman -S --needed gtk3 dbus gnome-keyring libsecret
# Debian / Ubuntu
sudo apt install libgtk-3-0 libdbus-1-3 gnome-keyring
# Fedora
sudo dnf install gtk3 dbus-libs gnome-keyring
```

### macOS

Descomprime y ejecuta `cotejo`. Los binarios **no están firmados**, así que macOS puede bloquearlos la primera vez:

```bash
xattr -d com.apple.quarantine ./cotejo
```

o abre con clic derecho → **Abrir**.

### Windows

Descomprime el `.zip` y ejecuta `cotejo.exe`. Como el programa no está firmado, SmartScreen puede mostrar un aviso: pulsa **Más información → Ejecutar de todos modos**.

## Uso

```bash
cotejo                         # abre la ventana
cotejo carpeta_izq carpeta_der # compara dos carpetas al abrir
```

- **Clic** selecciona, **Ctrl+clic** suma, **doble clic** abre las diferencias de un archivo, **clic derecho** copia al otro lado.
- **F5** repite la comparación.
- En la vista de un archivo: clic o arrastre para elegir líneas, **→ / ←** para pasarlas, **Ctrl+Z / Ctrl+Y** para deshacer y rehacer.
- **↑ Anterior / ↓ Siguiente** (o **F4** / **Mayús+F4**, **Alt+↓** / **Alt+↑**) recorren las diferencias de un archivo desplazando la vista; la diferencia actual se enmarca en naranja y el contador indica «Diferencia 3 de 12». Al llegar a la última, vuelve a la primera.
- **Ver: Todo el código / Solo diferencias** cambia lo que se muestra. En «Solo diferencias» las líneas iguales se agrupan en una barra «⋯ N líneas iguales»; un clic la despliega. Al pasar cambios, las líneas pasadas se marcan en turquesa y siguen visibles en ambos modos; con «Todo el código» ves el archivo completo resultante, incluso cuando ya no quedan diferencias.

## Sesiones

Una **sesión** guarda la comparación completa: los dos lados (carpetas locales o servidores SFTP/FTP), la rama de git abierta en solo lectura en cada uno, y las opciones «Solo diferencias» y «Verificar contenido remoto».

Para guardar una sesión, deja los dos lados como los quieres, escribe un nombre en el campo **Sesión** y pulsa **Guardar sesión**. Para usarla, elígela en la lista: se restauran las dos carpetas y se compara sola. Si guardas con el mismo nombre, se actualiza.

Si un lado es remoto y marcaste «Recordar contraseña», esta se guarda en el llavero del sistema al guardar la sesión y se rellena al cargarla; si no, hay que escribirla.

Los datos están en `~/.config/cotejo/sessions.json` (en Windows, `%APPDATA%\cotejo`; en macOS, `~/Library/Application Support/cotejo`) y no contienen contraseñas.

## Sitios remotos

En el menú **Administrar sitios** → **Agregar sitio…** se guarda un servidor (nombre, protocolo SFTP o FTP, host, puerto, usuario, autenticación y carpeta remota). **Administrar sitios…** permite editarlos, borrarlos o cargarlos en el lado izquierdo o derecho; también se cargan desde el menú **Sitios** de cada lado. Al cargar un sitio se lista su contenido de inmediato (si falta la contraseña, escríbela y pulsa **Listar**).

Los sitios se guardan en `sites.json`, sin contraseñas. Si marcas «Guardar la contraseña en el llavero del sistema», va al llavero.

## Estados en la lista de carpetas

| Icono | Color | Significado |
|---|---|---|
| ≠ | naranja | el contenido es distinto |
| ≈ | violeta | contenido idéntico; difieren la fecha de modificación o los permisos |
| ↵ | turquesa | el texto es igual; difieren los saltos de línea (LF, CRLF…) |
| ◀ / ▶ | azul / verde | solo existe a la izquierda / a la derecha |
| = | sin color | iguales |

La detección de metadatos se puede desactivar con la casilla **Detectar diferencias de metadatos**. Las fechas se comparan con una tolerancia de 2 segundos (2 minutos en FTP) y no se comparan con una rama de git. En servidores remotos, la comparación de saltos de línea necesita **Verificar contenido remoto**.

Las carpetas se expanden y contraen con el triángulo (o doble clic). En la tabla de comparación ambos lados se pliegan a la vez, porque las filas están alineadas; en el listado previo cada lado es independiente.

## Pestañas de archivos

- **Doble clic** en un archivo de la lista abre su comparación en una pestaña nueva; la pestaña **Carpetas** siempre queda disponible para seguir abriendo más. Cierra una pestaña con la **×** o con clic central. Si tiene cambios sin guardar, te avisa.
- **Comparar archivos…** (junto a «Comparar») abre dos archivos cualesquiera sin comparar carpetas.
- **Cambiar archivo** (arriba de cada lado) carga otro archivo en ese lado. Para un servidor, también puedes escribir una ruta relativa a la carpeta remota de la conexión.
- **Buscar** (Ctrl+F) e **Ir a línea** (Ctrl+G) están en el panel de cada lado y actúan sobre ese archivo. Como las filas de los dos archivos están alineadas, al saltar a una coincidencia o a una línea el otro archivo se desplaza a la fila asociada. **F3** y **Mayús+F3** recorren las coincidencias; Ctrl+F, Ctrl+G y F3 actúan sobre el último lado en el que hiciste clic.
- Las opciones comunes (deshacer, ver, navegar entre diferencias, igualar saltos de línea) están arriba; las de cada archivo (guardar, buscar, pasar líneas hacia él, copiar el otro archivo, metadatos) en su panel.
- Los cambios de una pestaña no se pierden al volver a la lista, y al guardar desde una pestaña la comparación de carpetas se actualiza sola al volver a ella.

## Compilar desde el código fuente

Necesitas [Rust](https://rustup.rs) 1.76 o superior.

```bash
git clone https://github.com/USUARIO/cotejo.git
cd cotejo
cargo run --release
```

Dependencias de sistema en Linux (Debian/Ubuntu):

```bash
sudo apt install build-essential pkg-config cmake libgtk-3-dev libxkbcommon-dev \
  libwayland-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev libssl-dev libdbus-1-dev
```

En Manjaro/Arch:

```bash
sudo pacman -S --needed base-devel git rust gtk3 libxkbcommon wayland libx11 \
  libxcursor libxrandr libxi mesa openssl dbus
```

Para un binario independiente de la versión de OpenSSL del sistema: `cargo build --release --features vendored`.

## Publicar una versión

El workflow de `.github/workflows/release.yml` compila para Linux, macOS (ARM e Intel) y Windows en cada subida a `main` y en cada Pull Request. Al subir una etiqueta que empiece por `v`, además publica un release con los binarios:

```bash
git tag v0.1.0
git push origin v0.1.0
```

## Seguridad

- Las contraseñas nunca se guardan en el archivo de sesiones: solo en el llavero del sistema y únicamente si lo pides.
- En SFTP se verifica la clave del servidor contra `~/.ssh/known_hosts` (los servidores nuevos se aceptan y se registran la primera vez).
- FTP no cifra la conexión; usa SFTP cuando puedas.
- Reemplazar archivos al copiar es definitivo; solo los guardados desde la vista de un archivo se pueden deshacer.

## Licencia

MIT. Consulta el archivo `LICENSE`.
