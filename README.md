# Mirror Mirror

Comparador de carpetas y archivos, de código abierto y escrito en Rust, inspirado en Beyond Compare.

- Compara carpetas de forma recursiva y archivos línea por línea, lado a lado.
- Funciona con carpetas **locales**, servidores **SFTP** y **FTP**, o con una **rama de git** en solo lectura.
- Muestra la rama actual, los cambios sin confirmar y las demás ramas de los repositorios git en una **lista desplegable**; permite cargar otra rama (solo lectura o checkout).
- Copia archivos y carpetas de un lado a otro (nuevos o reemplazando).
- En un archivo, pasa bloques o **líneas seleccionadas** de un lado al otro, con deshacer/rehacer y **deshacer guardado**.
- Vista de archivo con **todo el código** o **solo las diferencias** (con líneas de contexto a tu gusto); las líneas que pasas quedan marcadas en turquesa para ver el resultado.
- **Sesiones**: guarda una comparación (las dos carpetas, locales o remotas, la rama abierta en cada lado y las opciones) y vuelve a abrirla con un clic.
- La contraseña de un servidor, si quieres recordarla, va al **llavero del sistema** junto con la sesión.
- **Pestañas**: la comparación de carpetas es la pestaña base y cada archivo que abres se compara en su propia pestaña, sin perder la lista de carpetas.
- En cada pestaña puedes **cambiar cualquiera de los dos archivos** por otro (local, de un servidor o de un **sitio guardado**) con «Cambiar archivo».
- **Una sola vista, como en Beyond Compare**: al comparar dos archivos ves la comparación alineada con números de línea y, a la vez, puedes escribir directamente en cualquiera de los dos lados. No hay que cambiar entre «Editor» y «Diferencias». El botón **«Guardar cambios»** de cada lado se activa solo si hay cambios pendientes y se desactiva al deshacerlos (Ctrl+Z).
- **Metadatos y saltos de línea**: tamaño, fecha, permisos, tipo de saltos de línea (LF, CRLF, CR o mixtos), salto final y codificación de cada archivo, con lo que difiere resaltado; puedes convertir o igualar los saltos de línea al guardar.
- **Resaltado de sintaxis** (Rust, Python, JavaScript, C/C++, Java, HTML, CSS, JSON, YAML, Markdown, SQL, shell y muchos más), activado por defecto pero calculado aparte: los archivos se abren al instante y los colores llegan después. La casilla **«Resaltar sintaxis»** lo activa o desactiva para los dos archivos a la vez. Mientras escribes se usa texto plano y el color se aplica en cuanto haces una pausa, para que cada tecla sea inmediata.
- Al elegir una carpeta, su **estructura se lista al instante**, antes de comparar, como en un explorador: las carpetas se **expanden y contraen**, y las que contienen diferencias se **resaltan con un ámbar sobrio**.
- **Administrar sitios** (menú superior): guarda servidores SFTP/FTP como en el gestor de sitios de FileZilla y cárgalos en cualquiera de los dos lados con un clic.
- Menú **Ayuda** con **Información General** (atajos de teclado, versión y datos de la aplicación) y **Revisar actualizaciones…**.
- Comprobación automática de nuevas versiones al abrir el programa, con descarga e instalación desde el propio aviso cuando el sistema lo permite.
- La lista de carpetas distingue con otro color y otro icono los archivos que **solo difieren en metadatos** (fecha o permisos) o **solo en saltos de línea**.
- En la vista de archivo: **Buscar** e **Ir a línea** en cada lado (los dos archivos se desplazan juntos), y los controles de cada archivo están en su propio panel.
- Tema claro y oscuro, configurable en **Archivo → Preferencias**.
- **Carga optimizada**: las dos carpetas se listan en paralelo, los archivos locales se comparan en paralelo leyendo cada uno una sola vez, las conexiones a servidores se establecen a la vez y los dos archivos de una comparación se cargan simultáneamente sin calcular el resaltado. La escritura no bloquea la interfaz: el texto se actualiza al instante y las diferencias se recalculan al hacer una pausa.

## Descargar

Ve a la sección **Releases** del repositorio y descarga el archivo de tu sistema:

| Sistema | Archivo |
|---|---|
| Linux (x86_64) | `mirror-mirror-<versión>-linux-x86_64.tar.gz`, `mirror-mirror-linux-x86_64.AppImage` o `.deb` |
| macOS (universal) | `MirrorMirror-macos-universal.dmg` o `.zip` |
| Windows (x86_64) | `MirrorMirror-<versión>-windows-setup.exe` o `mirror-mirror-windows-x64.exe` |

Cada release incluye `SHA256SUMS` para verificar la integridad. Si la release está firmada con GPG, también incluye `SHA256SUMS.asc`, una firma `.asc` por archivo y la clave pública. Si no está firmada, incluye `UNSIGNED_BUILD.txt`. En Linux puedes verificar una release firmada con:

```bash
gpg --import mirror-mirror-signing-key.asc
gpg --verify SHA256SUMS.asc SHA256SUMS
sha256sum -c SHA256SUMS
```

### Linux

La forma recomendada es el tarball, que incluye el binario, `install.sh`, el acceso de menú y los iconos:

```bash
tar xzf mirror-mirror-<versión>-linux-x86_64.tar.gz
cd mirror-mirror-<versión>-linux-x86_64
./install.sh                 # instala en ~/.local, sin sudo
```

Para instalarlo para todos los usuarios:

```bash
sudo ./install.sh            # instala en /usr/local
# o
./install.sh --prefix=/ruta
```

Si prefieres no instalarlo, el binario y el AppImage también funcionan directamente. GitHub no conserva el permiso de ejecución al descargar, así que hay que dárselo una vez:

```bash
chmod +x mirror-mirror-linux-x86_64
./mirror-mirror-linux-x86_64

chmod +x mirror-mirror-linux-x86_64.AppImage
./mirror-mirror-linux-x86_64.AppImage
```

Si el AppImage muestra un error de FUSE, instala `libfuse2` o ejecútalo sin FUSE:

```bash
APPIMAGE_EXTRACT_AND_RUN=1 ./mirror-mirror-linux-x86_64.AppImage
```

En Debian/Ubuntu también puedes instalar el `.deb`:

```bash
sudo apt install ./mirror-mirror-linux-x86_64.deb
```

Requisitos: OpenSSL 3, libdbus, libsystemd, brotli, zstd y un servicio de llavero (GNOME Keyring o KWallet) si quieres recordar contraseñas.

```bash
# Manjaro / Arch
sudo pacman -S --needed openssl dbus systemd-libs brotli zstd gnome-keyring libsecret
# Debian / Ubuntu
sudo apt install libssl3 libdbus-1-3 libsystemd0 libbrotli1 libzstd1 zlib1g gnome-keyring
# Fedora
sudo dnf install openssl-libs dbus-libs systemd-libs brotli libzstd gnome-keyring
```

### macOS

Descarga el `.dmg` (o el `.zip`) y arrastra **Mirror Mirror** a Aplicaciones. Si la release trae credenciales de Apple Developer, el `.app` y el `.dmg` están firmados con **Developer ID** y notarizados. Si no, macOS puede pedir abrirlo con clic derecho → **Abrir** la primera vez.

### Windows

Descarga y ejecuta el instalador `MirrorMirror-<versión>-windows-setup.exe`. El ejecutable portable también funciona sin instalador. Si la release está firmada, ambos llevan Authenticode y sello de tiempo; si no, Windows mostrará un editor desconocido.

#### Si aparece SmartScreen

SmartScreen puede mostrar **«Windows protegió tu PC»** cuando el ejecutable no está firmado o cuando el certificado aún no tiene suficiente reputación. No significa por sí solo que el archivo sea peligroso.

1. **Comprueba primero la descarga.** En la página del release descarga `SHA256SUMS` y compara el hash en PowerShell:
   ```powershell
   Get-FileHash .\MirrorMirror-*-windows-setup.exe -Algorithm SHA256
   Select-String -Path .\SHA256SUMS -Pattern 'windows-setup'
   ```
   Los dos valores deben coincidir. Si no coinciden, **no ejecutes el archivo** y vuelve a descargarlo desde la página oficial del release.
2. Ejecuta el instalador. En el aviso de SmartScreen pulsa **Más información** y luego **Ejecutar de todos modos** (*More info → Run anyway*).
3. Si la release está firmada, comprueba la firma del ejecutable:
   ```powershell
   Get-AuthenticodeSignature .\MirrorMirror-*-windows-setup.exe | Format-List Status, SignerCertificate
   ```
   Debe aparecer `Status: Valid` y el fabricante reconocido. En una release sin firmar aparecerá `NotSigned`.

Descarga siempre los paquetes desde la sección **Releases** de este repositorio. No ejecutes copias recibidas por otros medios. Si el hash no coincide, no continúes.

La firma elimina el aviso de «editor desconocido»; SmartScreen puede seguir avisando hasta que el certificado gane reputación. Para macOS y para los detalles de verificación, consulta `PACKAGING.md`.

## Uso

```bash
mirror-mirror                         # abre la ventana
mirror-mirror carpeta_izq carpeta_der # compara dos carpetas al abrir
```

- **Clic** selecciona, **Ctrl+clic** suma, **doble clic** abre las diferencias de un archivo, **clic derecho** copia al otro lado o gestiona cada lado.
- En la tabla de comparación, el **clic derecho** abre «Lado izquierdo» y «Lado derecho» con **Nueva carpeta**, **Nuevo archivo**, **Renombrar** y **Borrar**. Cada acción afecta solo al lado elegido, aunque el elemento exista en los dos. Al crear sobre una carpeta se crea dentro de ella; sobre un archivo, a su mismo nivel. El menú **Nuevo** de la barra crea en la raíz de un lado. Borrar una carpeta elimina también todo su contenido y no se puede deshacer.
- Cuando los dos lados tienen una carpeta válida, la comparación **se inicia automáticamente**. Si cambias la carpeta de cualquiera de los lados (ruta local, sitio remoto o **Cargar** desde el explorador), se vuelve a comparar al instante.
- **F5** repite la comparación.
- En la vista de un archivo: **haz clic en el texto y escribe** directamente; el cursor, la selección con arrastre o Mayús+clic, Copiar/Cortar/Pegar y las flechas funcionan como en un editor. Intro parte la línea y Retroceso al principio la une con la anterior.
- En el texto, **doble clic** elige la palabra bajo el cursor. **Clic en el margen** (número de línea) o **Ctrl+clic** elige filas completas para pasarlas al otro lado, y **doble clic en el margen** elige el bloque entero. Los botones centrales **→ / ←** pasan el bloque completo.
- **↑ Anterior / ↓ Siguiente** (o **F4** / **Mayús+F4**, **Alt+↓** / **Alt+↑**) recorren las diferencias de un archivo desplazando la vista; la diferencia actual se enmarca en naranja y el contador indica «Diferencia 3 de 12». Al llegar a la última, vuelve a la primera.
- **Ver: Todo el código / Solo diferencias** cambia lo que se muestra. En «Solo diferencias» las líneas iguales se agrupan en una barra «⋯ N líneas iguales»; un clic la despliega. La edición funciona igual en ambos modos. Al pasar cambios, las líneas pasadas se marcan en turquesa y siguen visibles.

## Línea de comandos (CLI)

El mismo binario funciona sin abrir la ventana, por ejemplo en un servidor sin `DISPLAY` o en un pipeline de CI/CD:

```bash
mirror-mirror diff <IZQ> <DER> [--semantic] [--format text|json|html] [--output informe.html]
mirror-mirror db-diff --left <PERFIL_O_URI> --right <PERFIL_O_URI> [--schema-only] [--export-sql patch.sql]
```

- `db-diff` acepta el **nombre o id de un perfil guardado** o una URI (`sqlite:///ruta.db`, `postgres://usuario:clave@host/base`, `mysql://usuario:clave@host/base`). Las contraseñas de los perfiles se leen del llavero.
- `diff` compara carpetas o dos archivos; con `--semantic` aplica la normalización de JSON, YAML, TOML, CSV y TSV.
- Códigos de salida: `0` sin diferencias, `1` con diferencias y `2` ante un error de ejecución o de conexión.

## Preferencias

**Archivo → Preferencias** abre una ventana fija centrada con un panel de secciones a la izquierda y las opciones de la sección a la derecha.

- **General → Apariencia**: elige el tema **Claro** u **Oscuro**. El cambio se aplica al instante.
- **Comparar Carpetas**: elige una **fuente instalada en el sistema** (o la predeterminada) y su **tamaño** entre 8 y 24 puntos. La fuente y el tamaño se aplican a las filas del árbol y de la tabla del comparador de carpetas, en los dos paneles, con una vista previa en la propia ventana. El peso y la fecha se recolocan automáticamente para seguir siendo legibles con fuentes grandes.
- **Comparar archivos**: elige una **fuente monoespaciada** instalada en el sistema (o la predeterminada) y su **tamaño**. Se aplica al texto y a los números de línea de la vista de comparación de archivos.

Los cambios se guardan en `preferences.json` dentro de la carpeta de configuración, por lo que se recuerdan al volver a abrir la aplicación.

## Actualizaciones

Al abrir la aplicación se consulta el último release publicado en `github.com/ivanimatrix/mirror-mirror`. Si hay una versión más nueva se muestra un aviso con las novedades y las opciones **Actualizar ahora** o **Más tarde**. También puedes comprobarlo manualmente desde **Ayuda → Revisar actualizaciones…**.

La actualización descarga el archivo correspondiente al sistema y a la instalación:

- **Linux portable**: reemplaza el ejecutable actual.
- **AppImage**: reemplaza el propio archivo `.AppImage` y permite reiniciar.
- **macOS**: reemplaza el binario universal de la aplicación.
- **Windows**: descarga el nuevo `.exe` y usa un pequeño script que espera a que la aplicación se cierre, reemplaza el archivo y la vuelve a abrir.

Si la carpeta de instalación está protegida (por ejemplo `/usr/bin` o `Program Files`), la aplicación no intenta saltarse los permisos: muestra el mensaje y el enlace al release para completar la instalación manualmente. La comprobación automática falla en silencio si no hay conexión; la comprobación manual sí muestra el error.

## Sesiones

Una **sesión** guarda la comparación completa: los dos lados (carpetas locales o servidores SFTP/FTP), la rama de git abierta en solo lectura en cada uno, y las opciones «Solo diferencias» y «Verificar contenido remoto».

Para guardar una sesión, deja los dos lados como los quieres, escribe un nombre en el campo **Sesión** y pulsa **Guardar sesión**. Para usarla, elígela en la lista: se restauran las dos carpetas y se compara sola. Si guardas con el mismo nombre, se actualiza.

Si un lado es remoto y marcaste «Recordar contraseña», esta se guarda en el llavero del sistema al guardar la sesión y se rellena al cargarla; si no, hay que escribirla.

Los datos están en `~/.config/cotejo/sessions.json` (en Windows, `%APPDATA%\cotejo`; en macOS, `~/Library/Application Support/cotejo`) y no contienen contraseñas. La carpeta de datos conserva el nombre original `cotejo` para no perder las sesiones y contraseñas ya guardadas.

## Sitios remotos

En el menú **Administrar sitios** → **Agregar sitio…** se guarda un servidor (nombre, protocolo SFTP o FTP, host, puerto, usuario, autenticación y carpeta remota). **Administrar sitios…** permite editarlos, borrarlos o cargarlos en el lado izquierdo o derecho; también se cargan desde el menú **Sitios** de cada lado. Al cargar un sitio se lista su contenido de inmediato (si falta la contraseña, escríbela y pulsa **Listar**).

Junto a **Ruta remota** puedes pulsar **Enter** para listar esa carpeta o **Navegar…** para abrir un explorador del servidor: recorre las carpetas (doble clic entra, **Subir un nivel** o la fila **..** retrocede, incluso desde el home hasta la raíz, **Recargar** actualiza) y pulsa **Cargar** para dejar la carpeta elegida en ese lado y listarla para comparar.

Los sitios se guardan en `sites.json`, sin contraseñas. Si marcas «Guardar la contraseña en el llavero del sistema», va al almacén de secretos del sistema operativo: **Administrador de credenciales** en Windows, **Llavero** en macOS y **GNOME Keyring/KWallet** en Linux.

En SFTP, la primera conexión recuerda la clave del servidor en `~/.ssh/known_hosts`. Si el servidor se reinstaló o cambió su clave, la conexión se detiene y muestra **«Actualizar clave del host»**; úsalo solo si el cambio es legítimo. En Windows la ruta se resuelve con `%USERPROFILE%` (no con la ruta POSIX de Git Bash).

## Estados en la lista de carpetas

| Icono | Color | Significado |
|---|---|---|
| ≠ | ámbar | el contenido es distinto |
| ≈ | violeta | contenido idéntico; difieren la fecha de modificación o los permisos |
| ↵ | turquesa | el texto es igual; difieren los saltos de línea (LF, CRLF…) |
| ◀ / ▶ | azul / verde | solo existe a la izquierda / a la derecha |
| = | sin color | iguales |

La detección de metadatos se puede desactivar con la casilla **Detectar diferencias de metadatos**. Las fechas se comparan con una tolerancia de 2 segundos (2 minutos en FTP) y no se comparan con una rama de git. En servidores remotos, la comparación de saltos de línea necesita **Verificar contenido remoto**.

Las carpetas se expanden y contraen con el icono de carpeta (cerrada/abierta) o con doble clic. Los archivos se distinguen con su propio icono de documento. En la tabla de comparación ambos lados se pliegan a la vez, porque las filas están alineadas; en el listado previo cada lado es independiente.

## Pestañas de archivos

- **Doble clic** en un archivo de la lista abre su comparación en una pestaña nueva; la pestaña **Carpetas** siempre queda disponible para seguir abriendo más. Cierra una pestaña con la **×** o con clic central. Si tiene cambios sin guardar, te avisa.
- **Comparar archivos…** (junto a «Comparar») abre dos archivos cualesquiera sin comparar carpetas.
- **Cambiar archivo** (arriba de cada lado) carga otro archivo en ese lado. Para un servidor, también puedes escribir una ruta relativa a la carpeta remota de la conexión.
- **Buscar** (Ctrl+F) e **Ir a línea** (Ctrl+G) están en el panel de cada lado y actúan sobre ese archivo. Como las filas de los dos archivos están alineadas, al saltar a una coincidencia o a una línea el otro archivo se desplaza a la fila asociada. **F3** y **Mayús+F3** recorren las coincidencias; Ctrl+F, Ctrl+G y F3 actúan sobre el último lado en el que hiciste clic.
- Las opciones comunes (deshacer/rehacer, ver, navegar entre diferencias, igualar saltos de línea) están arriba; las de cada archivo (guardar, buscar, ir a línea, pasar las líneas elegidas, copiar el otro archivo, metadatos) en su panel.
- Los cambios de una pestaña no se pierden al volver a la lista, y al guardar desde una pestaña la comparación de carpetas se actualiza sola al volver a ella.
- **Cambios externos**: si otro programa modifica un archivo local abierto, al volver a su pestaña se muestra un aviso que pregunta si quieres **recargarlo desde el disco** o **mantener lo que tienes**. Al recargar solo se relee el lado que cambió, así que las ediciones sin guardar del otro lado se conservan.

## Compilar desde el código fuente

Necesitas [Rust](https://rustup.rs) 1.76 o superior.

```bash
git clone https://github.com/USUARIO/mirror-mirror.git
cd mirror-mirror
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

En **macOS** OpenSSL no viene instalado con el sistema; compila con el runtime incluido:

```bash
cargo build --release --features vendored
```

O instala OpenSSL con Homebrew y define `OPENSSL_DIR` si prefieres enlazarlo dinámicamente.

Si eres mantenedor y vas a publicar una release, las instrucciones de publicación y firma están en [`docs/PUBLICAR.md`](docs/PUBLICAR.md).

## Seguridad

- Las contraseñas nunca se guardan en el archivo de sesiones: solo en el llavero del sistema y únicamente si lo pides.
- En SFTP se verifica la clave del servidor contra `~/.ssh/known_hosts` (los servidores nuevos se aceptan y se registran la primera vez).
- FTP no cifra la conexión; usa SFTP cuando puedas.
- Reemplazar archivos al copiar es definitivo; solo los guardados desde la vista de un archivo se pueden deshacer.

## Licencia

MIT. Consulta el archivo `LICENSE`.
