<p align="center">
  <img src="assets/icon.svg" alt="Mirror Mirror" width="128" height="128">
</p>

<h1 align="center">Mirror Mirror</h1>

<p align="center">
  <strong>Comparador de carpetas y archivos de código abierto, escrito en Rust, inspirado en Beyond Compare.</strong>
</p>

<p align="center">
  <a href="https://github.com/ivanimatrix/mirror-mirror/releases/latest">
    <img alt="Última versión" src="https://img.shields.io/github/v/release/ivanimatrix/mirror-mirror?label=Release&sort=semver">
  </a>
  <img alt="Versión" src="https://img.shields.io/github/v/tag/ivanimatrix/mirror-mirror?label=Version&sort=semver">
  <a href="https://github.com/ivanimatrix/mirror-mirror/blob/main/LICENSE">
    <img alt="Licencia MIT" src="https://img.shields.io/badge/Licencia-MIT-blue.svg">
  </a>
  <a href="https://github.com/ivanimatrix/mirror-mirror/actions">
    <img alt="CI" src="https://github.com/ivanimatrix/mirror-mirror/workflows/CI/badge.svg">
  </a>
  <a href="https://rust-lang.org">
    <img alt="Rust" src="https://img.shields.io/badge/Rust-1.88%2B-orange.svg">
  </a>
</p>

---

Compara carpetas de forma recursiva y archivos línea por línea, lado a lado. Funciona con carpetas **locales**, servidores **SFTP** y **FTP**, o con **ramas de git** de la misma carpeta, incluidas las diferencias entre dos ramas que se pueden aplicar como un commit.

## ✨ Características principales

- **Comparación de carpetas**: lista instantánea y verificación progresiva en paralelo (hilos locales y conexiones remotas reutilizadas), con prioridad para las carpetas que despliegas o abres. Expansión/contracción de carpetas, resaltado ámbar en carpetas con diferencias, apertura, edición y guardado de archivos con doble clic incluso mientras la verificación sigue en curso, y exclusión manual de archivos o carpetas desde el menú contextual sin borrarlos ni recomparar. Las carpetas que se quedan sin contenido visible tras aplicar filtros o exclusiones se ocultan automáticamente.
- **Comparación de archivos**: vista alineada con números de línea, edición directa en ambos lados, deshacer/rehacer y **deshacer guardado** (Ctrl+Z tras guardar).
- **Vistas Side-by-Side, Unified e Inline**: dos paneles alineados, columna única con doble numeración o vista compacta solo de diferencias, con **Fold Unchanged**, **Show Whitespace**, ajuste de líneas (**Wrap**) y detección de bloques movidos.
- **Bloques movidos**: detecta líneas y bloques reubicados —también con cambios pequeños y longitudes grandes—, los resalta en morado y dibuja una cinta entre origen y destino; las insignias `[Moved …]` permiten saltar al bloque opuesto.
- **Dos modos de vista**: *Todo el código* o *Solo diferencias* (con líneas de contexto configurables y barras desplegables «⋯ N líneas iguales»).
- **Barra de rutas con autocompletado**: una sola barra por panel, local o remota, con historial (`←`/`→`), refresco (`↻`), sugerencias de solo carpetas y `Examinar…`. Al elegir una carpeta con clic, `Tab` o `Enter` se lista o se vuelve a comparar al instante. El desplegable **Lugares** de cada lado carga un sitio guardado o «Este equipo» directamente en esa barra.
- **Pestañas**: la comparación de carpetas es la pestaña base; cada archivo se abre en su propia pestaña sin perder la lista. Los controles globales (tema, densidad, preferencias y ayuda) ocupan una fila fija por encima de las pestañas, y cuando estas no caben aparecen flechas `◀`/`▶` en una zona reservada a la derecha de la barra, separadas de la tira de pestañas.
- **Cambiar archivo** en cualquier pestaña: carga otro archivo local, remoto o de un **sitio guardado**.
- **Soporte remoto**: SFTP (con verificación de `known_hosts`) y FTP/FTPS; gestor de sitios al estilo FileZilla. La comparación remota usa un pool acotado de conexiones reutilizadas (hasta 4 en SFTP con un solo lado remoto y 2 por lado en FTP o entre dos servidores), evita descargar dos veces el mismo archivo y respeta prioridades y cancelación.
- **Git**: muestra la rama actual, cambios sin confirmar y lista de ramas; permite cargar otra rama, comparar la misma carpeta entre dos ramas, cambiar la carpeta de trabajo a cualquiera de las ramas comparadas y pasar diferencias de una a otra creando un commit en la rama de destino.
- **Database Compare**: compara esquemas y datos entre PostgreSQL, MySQL/MariaDB y SQLite, con perfiles, túnel SSH, filtros por lado, modo exacto/checksum, generación de SQL DDL/DML y aplicación con control de riesgos.
- **Renombrados y movimientos**: detecta archivos reubicados por tamaño + hash completo y los incorpora a la simulación de sincronización.
- **Herramientas**: comparador hexadecimal/ASCII y comparador visual de imágenes con zoom, superposición y mapa de diferencias.
- **Diff semántico ampliado**: JSON, YAML, TOML, CSV/TSV, XML, HTML, INI, `.properties`, Markdown y SQL.
- **Informes Database Compare**: exportación HTML, CSV y JSON con estadísticas, opciones, advertencias y diferencias por fila.
- **Líneas y bloques**: selección por líneas (clic en margen), bloques (doble clic en margen) y paso bidireccional con botones centrales → / ←; las líneas pasadas se marcan en turquesa.
- **Metadatos, saltos de línea y codificación**: tamaño, fecha, permisos, tipo de salto (LF/CRLF/CR/mixtos), salto final y codificación detectada (UTF-8, UTF-8 con BOM, ISO-8859-1, Windows-1252, UTF-16 LE/BE). Los archivos no UTF-8 se pueden editar y guardar conservando su codificación o convirtiéndola al guardar; si algún carácter no se puede representar, no se guarda para no corromper el archivo. Los binarios con bytes NUL siguen sin vista de texto.
- **Exclusiones de texto**: oculta archivos cuya única diferencia de contenido sea un texto literal configurado (por ejemplo, una línea de versión generada); si además cambia cualquier otra cosa, el archivo sigue visible.
- **Exclusiones avanzadas (por diferencias)**: excluir archivos que coincidan con patrones específicos en el contenido. Puedes usar patrones literales o expresiones regulares para definir qué líneas deben omitirse al comparar (por ejemplo, ocultar diferencias en líneas de versión generadas o timestamps).
- **Exclusiones manuales por ruta**: con clic derecho → **Excluir…** ocultas archivos o carpetas de ambos paneles sin borrarlos del disco; **Incluir de nuevo** en la ventana Exclusiones los restaura al instante sin recomparar. Las rutas excluidas se guardan con la sesión o el workspace y dejan de contar como diferencias; las carpetas que quedan vacías por la exclusión se ocultan.
- **Resaltado de sintaxis** diferido (Rust, Python, JS/TS, C/C++, Java, HTML, CSS, JSON, YAML, Markdown, SQL, shell…): abre al instante, colorea en pausa.
- **Sesiones**: guarda la comparación completa (dos lados, ramas, opciones de comparación, exclusiones de texto, por diferencias y rutas excluidas manualmente) y vuelve a abrirla con un clic; **Administrar sesiones** muestra al instante los detalles de cada una (carpetas locales o remotas, servidor, ramas, fechas de creación y última modificación, opciones y exclusiones); contraseñas en el llavero del sistema.
- **Búsqueda e Ir a línea** por lado (Ctrl+F / Ctrl+G), con desplazamiento sincronizado.
- **Navegación entre diferencias**: ↑/↓ (F4 / Mayús+F4, Alt+↓/↑), contador «Diferencia 3 de 12», enmarcado naranja.
- **Tema claro/oscuro** configurable en *Archivo → Preferencias*. En modo oscuro las filas modificadas usan azul frío y el texto, los números de línea, los signos y el resaltado intralínea mantienen contraste legible sobre los fondos de diff.
- **CLI** para servidores/CI: `mirror-mirror diff <IZQ> <DER> [--semantic] [--format text|json|html]` y `db-diff` para bases de datos.
- **Actualizaciones automáticas**: comprobación al inicio, descarga e instalación desde el aviso (según permisos).
- **Seguridad**: contraseñas solo en llavero del sistema; SFTP verifica `known_hosts`; FTP sin cifrado (prefiere SFTP).

## 📦 Descargar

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

Descarga y ejecuta el instalador `MirrorMirror-<versión>-windows-setup.exe`. El instalador **no requiere permisos de administrador** y coloca la aplicación en `%LOCALAPPDATA%\Programs\MirrorMirror` (carpeta de tu usuario), lo que permite actualizaciones automáticas silenciosas sin UAC. El ejecutable portable también funciona sin instalador. Si la release está firmada, ambos llevan Authenticode y sello de tiempo; si no, Windows mostrará un editor desconocido.

**Si tenías una versión anterior instalada en `Program Files`**: la primera actualización detectará la ubicación protegida y **migrará automáticamente** la instalación a tu perfil de usuario, creando accesos directos en el Menú Inicio y el Escritorio. Las siguientes actualizaciones serán completamente automáticas.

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

## 🚀 Uso

```bash
mirror-mirror                         # abre la ventana
mirror-mirror carpeta_izq carpeta_der # compara dos carpetas al abrir
```

- **Clic** selecciona, **Ctrl+clic** suma, **doble clic** abre las diferencias de un archivo, **clic derecho** copia al otro lado o gestiona cada lado. La lista aparece en cuanto se listan las dos carpetas y puedes abrir un archivo con doble clic aunque la verificación del contenido siga en curso; la fila se actualiza cuando termina la revisión general.
- En la tabla de comparación, el **clic derecho** abre «Lado izquierdo» y «Lado derecho» con **Nueva carpeta**, **Nuevo archivo**, **Renombrar** y **Borrar**. Cada acción afecta solo al lado elegido, aunque el elemento exista en los dos. Al crear sobre una carpeta se crea dentro de ella; sobre un archivo, a su mismo nivel. El menú **Nuevo** de la barra crea en la raíz de un lado. Borrar una carpeta elimina también todo su contenido y no se puede deshacer.
- Cuando los dos lados tienen una carpeta válida, la comparación **se inicia automáticamente**. Si cambias la carpeta de cualquiera de los lados (ruta local, sitio remoto o **Cargar** desde el explorador), se vuelve a comparar al instante.
- **Clic derecho → Excluir…** oculta el archivo o la carpeta (con todo su contenido) de ambos paneles sin borrar nada; puedes restaurarla desde **Exclusiones… → Incluir de nuevo** sin volver a comparar. Al abrir o desplegar una carpeta, o hacer doble clic en ella en el árbol, su verificación se adelanta en la cola de comparación; si aún no se estaba comparando, el doble clic en el árbol lanza la comparación en segundo plano.
- Cada panel tiene una **única barra de ruta**. Haz clic en la ruta para editarla: mientras escribes se sugieren únicamente carpetas del directorio (también en servidores remotos); elige una con clic, `Tab` o las flechas `↑`/`↓` y `Enter`. Al confirmar con `Enter` o al salir del campo se lista la carpeta o se relanza la comparación. Las flechas `←`/`→` recorren el historial de rutas, `↻` refresca el listado o la comparación y `Examinar…` abre el selector de carpeta local o el explorador remoto. El desplegable **Lugares** de cada lado aplica el sitio guardado o «Este equipo» en esa misma barra.
- **F5** repite la comparación.
- En la vista de un archivo: **haz clic en el texto y escribe** directamente; el cursor, la selección con arrastre o Mayús+clic, Copiar/Cortar/Pegar y las flechas funcionan como en un editor. Intro parte la línea y Retroceso al principio la une con la anterior.
- En el texto, **doble clic** elige la palabra bajo el cursor. **Clic en el margen** (número de línea) o **Ctrl+clic** elige filas completas para pasarlas al otro lado, y **doble clic en el margen** elige el bloque entero. Los botones centrales **→ / ←** pasan el bloque completo.
- **↑ Anterior / ↓ Siguiente** (o **F4** / **Mayús+F4**, **Alt+↓** / **Alt+↑**) recorren las diferencias de un archivo desplazando la vista; la diferencia actual se enmarca en naranja y el contador indica «Diferencia 3 de 12». Al llegar a la última, vuelve a la primera.
- **Ver: Todo el código / Solo diferencias** cambia lo que se muestra. En «Solo diferencias» las líneas iguales se agrupan en una barra «⋯ N líneas iguales»; un clic la despliega. La edición funciona igual en ambos modos. Al pasar cambios, las líneas pasadas se marcan en turquesa y siguen visibles.

## ⌨️ Línea de comandos (CLI)

El mismo binario funciona sin abrir la ventana, por ejemplo en un servidor sin `DISPLAY` o en un pipeline de CI/CD:

```bash
mirror-mirror diff <IZQ> <DER> [--semantic] [--format text|json|html] [--output informe.html]
mirror-mirror db-diff --left <PERFIL_O_URI> --right <PERFIL_O_URI> [--schema <ESQUEMA>] [--schema-only] [--export-sql patch.sql]
```

- `db-diff` acepta el **nombre o id de un perfil guardado** o una URI (`sqlite:///ruta.db`, `postgres://usuario:clave@host/base`, `mysql://usuario:clave@host/base`). Las contraseñas de los perfiles se leen del llavero.
- `diff` compara carpetas o dos archivos; con `--semantic` aplica la normalización de JSON, YAML, TOML, CSV/TSV, XML, HTML, INI, `.properties`, Markdown y SQL.
- Códigos de salida: `0` sin diferencias, `1` con diferencias y `2` ante un error de ejecución o de conexión.

## ⚙️ Preferencias

**Archivo → Preferencias** abre una ventana fija centrada con un panel de secciones a la izquierda y las opciones de la sección a la derecha.

- **General → Apariencia**: elige el tema **Claro** u **Oscuro**. El cambio se aplica al instante.
- **General → Idioma**: elige el idioma de la interfaz (**Español**, **Inglés**, **Francés** o **Portugués**). El cambio se aplica al instante y se guarda automáticamente. El idioma por defecto es **Español**.
- **Comparar Carpetas**: elige una **fuente instalada en el sistema** (o la predeterminada) y su **tamaño** entre 8 y 24 puntos. La fuente y el tamaño se aplican a las filas del árbol y de la tabla del comparador de carpetas, en los dos paneles, con una vista previa en la propia ventana. El peso y la fecha se recolocan automáticamente para seguir siendo legibles con fuentes grandes.
- **Comparar archivos**: elige una **fuente monoespaciada** instalada en el sistema (o la predeterminada) y su **tamaño**. Se aplica al texto y a los números de línea de la vista de comparación de archivos.

Los cambios se guardan en `preferences.json` dentro de la carpeta de configuración, por lo que se recuerdan al volver a abrir la aplicación.

## 🧱 Compilar desde el código

Requisitos: **Rust 1.88+** y las dependencias de sistema indicadas en `PACKAGING.md` (GTK 3, libssh2, OpenSSL y D-Bus en Linux). SQLite se compila incluido; PostgreSQL y MySQL/MariaDB se usan por red y no necesitan bibliotecas cliente adicionales.

```bash
cargo build --release --locked
cargo test --locked
```

La integración SQL real es opcional y se activa con `MIRROR_TEST_PG_URL`, `MIRROR_TEST_MYSQL_URL` y `MIRROR_TEST_MARIADB_URL`; los comandos y las mediciones reproducibles están en `docs/PERFORMANCE.md`.

## 🔄 Actualizaciones

Al abrir la aplicación se consulta el último release publicado en `github.com/ivanimatrix/mirror-mirror`. Si hay una versión más nueva se muestra un aviso con las novedades y las opciones **Actualizar ahora** o **Más tarde**. También puedes comprobarlo manualmente desde **Ayuda → Revisar actualizaciones…**.

La actualización descarga el archivo correspondiente al sistema y a la instalación:

- **Linux portable**: reemplaza el ejecutable actual.
- **AppImage**: reemplaza el propio archivo `.AppImage` y permite reiniciar.
- **macOS**: reemplaza el binario universal de la aplicación.
- **Windows**: descarga el nuevo `.exe` y usa un pequeño script que espera a que la aplicación se cierre, reemplaza el archivo y la vuelve a abrir.
- **Iconos**: al arrancar, la nueva versión reinstala sus iconos en el prefijo de Linux (`share/icons`, `.desktop`), en el `.app` de macOS y en `icon.ico` de Windows si estaban instalados. Así una actualización desde versiones anteriores también refresca el icono.

Si la carpeta de instalación está protegida (por ejemplo `/usr/bin` o `Program Files`), la aplicación no intenta saltarse los permisos: muestra el mensaje y el enlace al release para completar la instalación manualmente. La comprobación automática falla en silencio si no hay conexión; la comprobación manual sí muestra el error.

## 💾 Sesiones

Una **sesión** guarda la comparación completa: los dos lados (carpetas locales o servidores SFTP/FTP), la rama de git abierta en cada uno, las opciones de comparación (solo diferencias, solo contenido, comparación profunda, metadatos, ignorar `.gitignore`), las exclusiones de texto y por diferencias de cada panel y las rutas excluidas manualmente. Los workspaces también conservan estas opciones y exclusiones.

Para guardar una sesión, deja los dos lados como los quieres, escribe un nombre en el campo **Sesión** y pulsa **Guardar sesión**. Para usarla, elígela en la lista: se restauran las dos carpetas y se compara sola. Si guardas con el mismo nombre, se actualiza.

Si un lado es remoto y marcaste «Recordar contraseña», esta se guarda en el llavero del sistema al guardar la sesión y se rellena al cargarla; si no, hay que escribirla.

### Administrar sesiones

En **Archivo → Administrar sesiones…** puedes buscar, cargar, renombrar, borrar y crear sesiones nuevas. Al hacer **clic en una sesión guardada**, el panel derecho muestra sus detalles sin abrirla:

- **Lado izquierdo y derecho**: indica si cada carpeta es **local** o **remota** (SFTP, FTP o FTPS), muestra la ruta local o la carpeta remota y, en conexiones remotas, el servidor (`usuario@host:puerto`) y el método de autenticación. Si había una rama de git abierta en ese lado, también aparece.
- **Fechas**: muestra la **fecha de creación** de la sesión y la **fecha de su última modificación**.
- **Configuración**: resume las opciones activas (solo diferencias, solo contenido, comparación profunda, metadatos, ignorar `.gitignore`) y las exclusiones de texto, por diferencias y rutas excluidas manualmente.

La fecha de creación se conserva al actualizar o renombrar una sesión. En sesiones antiguas que no tenían ese dato se muestra la fecha de su última modificación. Para abrir una sesión, haz **doble clic** sobre ella o pulsa **Cargar sesión**.

Los datos están en `~/.config/mirror-mirror/sessions.json` (en Windows, `%APPDATA%\mirror-mirror`; en macOS, `~/Library/Application Support/mirror-mirror`) y no contienen contraseñas.

## 🌐 Sitios remotos

En el menú **Administrar sitios** → **Agregar sitio…** se guarda un servidor (nombre, protocolo SFTP o FTP, host, puerto, usuario, autenticación y carpeta remota). **Administrar sitios…** permite editarlos, borrarlos o cargarlos en el lado izquierdo o derecho; también se cargan desde el menú **Sitios** de cada lado. Al cargar un sitio se lista su contenido de inmediato (si falta la contraseña, escríbela y pulsa el botón `↻` de refresco de la barra de ruta).

En la barra de ruta remota puedes escribir la carpeta y pulsar **Enter** o `↻` para listarla, o pulsar **Examinar…** para abrir un explorador del servidor: recorre las carpetas (doble clic entra, **Subir un nivel** o la fila **..** retrocede, incluso desde el home hasta la raíz, **Recargar** actualiza) y pulsa **Cargar** para dejar la carpeta elegida en ese lado y listarla para comparar. El desplegable **Lugares** de cada lado carga un sitio guardado o «Este equipo» directamente en la barra de ruta de ese panel.

Los sitios se guardan en `sites.json`, sin contraseñas. Si marcas «Guardar la contraseña en el llavero del sistema», va al almacén de secretos del sistema operativo: **Administrador de credenciales** en Windows, **Llavero** en macOS y **GNOME Keyring/KWallet** en Linux.

En SFTP, la primera conexión recuerda la clave del servidor en `~/.ssh/known_hosts`. Si el servidor se reinstaló o cambió su clave, la conexión se detiene y muestra **«Actualizar clave del host»**; úsalo solo si el cambio es legítimo. En Windows la ruta se resuelve con `%USERPROFILE%` (no con la ruta POSIX de Git Bash).

## 🏷️ Estados en la lista de carpetas

| Icono | Color | Significado |
|---|---|---|
| M! | ámbar | diferencia en el contenido de un archivo de texto |
| M | ámbar | modificado: contenido binario, metadatos o saltos de línea |
| + / - | verde / azul | solo existe a la derecha / a la izquierda |
| ≠ | ámbar | carpeta con diferencias dentro |
| = | sin color | iguales |

La detección de metadatos se puede desactivar con la casilla **Detectar diferencias de metadatos**. Las fechas se comparan con una tolerancia de 2 segundos (2 minutos en FTP) y no se comparan con una rama de git. En servidores remotos, la comparación rápida no descarga archivos: muestra `M` cuando difiere el tamaño sin confirmar que sea texto. Al abrir un archivo en su pestaña, su contenido se verifica y la fila actualiza su insignia (por ejemplo, a `M!` si el texto difiere). Para distinguir `M!` de `M` y detectar saltos de línea en todos los archivos remotos, activa **Verificar contenido remoto**. Las diferencias que solo afectan a los saltos de línea (LF/CRLF/CR/mixtos o la presencia del salto final) no cuentan como diferencia de contenido: se muestran como `M`, no como `M!`.

Con **Exclusiones de texto…** puedes indicar, una por línea, cadenas literales que se ignoran al comparar el contenido. Si dos archivos solo difieren en esas cadenas (por ejemplo, una línea de versión generada), el archivo se oculta de la comparación; si además cambia cualquier otra cosa, sigue visible. Solo se aplica cuando el contenido está verificado (archivos locales o **Verificar contenido remoto**) y en archivos de hasta 64 MB.

Las carpetas se expanden y contraen con el icono de carpeta (cerrada/abierta) o con doble clic. Los archivos se distinguen con su propio icono de documento. En la tabla de comparación ambos lados se pliegan a la vez, porque las filas están alineadas; en el listado previo cada lado es independiente.

## 📑 Pestañas de archivos

- **Doble clic** en un archivo de la lista abre su comparación en una pestaña nueva, también mientras la comparación de carpetas sigue verificando el contenido; puedes editarlo y guardarlo sin esperar a que el escaneo termine, y la pestaña **Carpetas** siempre queda disponible para seguir abriendo más. Cierra una pestaña con la **×** o con clic central. Si tiene cambios sin guardar, te avisa.
- Cuando las pestañas no caben en el ancho disponible, usa las flechas `◀`/`▶` situadas en el extremo derecho de la barra para desplazarlas horizontalmente; los controles globales de tema, densidad, preferencias y ayuda quedan en una fila fija superior y no se desplazan con las pestañas.
- **Comparar archivos…** (junto a «Comparar») abre dos archivos cualesquiera sin comparar carpetas.
- **Cambiar archivo** (arriba de cada lado) carga otro archivo en ese lado. También puedes hacer clic directamente en la ruta de la cabecera y escribir otra ruta a mano (Enter o clic fuera para aplicarla; Esc para cancelar). Mientras escribes se muestran sugerencias de los archivos y carpetas del directorio; puedes elegirlas con clic, con **Tab** o con las flechas **↑/↓** y **Enter**. Para un servidor, acepta la ruta completa mostrada o una ruta relativa a la carpeta remota de la conexión.
- **Buscar** (Ctrl+F) e **Ir a línea** (Ctrl+G) están en el panel de cada lado y actúan sobre ese archivo. Como las filas de los dos archivos están alineadas, al saltar a una coincidencia o a una línea el otro archivo se desplaza a la fila asociada. **F3** y **Mayús+F3** recorren las coincidencias; Ctrl+F, Ctrl+G y F3 actúan sobre el último lado en el que hiciste clic.
- Las opciones comunes (deshacer/rehacer, ver, navegar entre diferencias, igualar saltos de línea) están arriba; las de cada archivo (guardar, buscar, ir a línea, pasar las líneas elegidas, copiar el otro archivo, metadatos) en su panel.
- **Vistas y opciones del diff**: la barra de la pestaña permite elegir **Side-by-Side**, **Unified** o **Inline**, activar **Fold Unchanged**, **Show Whitespace**, **Detect Moved** y cambiar el algoritmo (**Histogram**, **Myers**, **Patience**). **Wrap** ajusta las líneas largas y recalcula las cintas de bloques movidos.
- **Bloques movidos**: con **Detect Moved** activo, los bloques reubicados se marcan en morado; en **Side-by-Side** una cinta conecta la parte visible del origen con la del destino, aunque el bloque sea grande y quede parcialmente fuera de pantalla. Si un extremo no está visible, la insignia clicable `[Moved to/from L…]` lleva directamente a él; los movimientos aproximados se distinguen con `≈`.
- Los cambios de una pestaña no se pierden al volver a la lista, y al guardar desde una pestaña la comparación de carpetas actualiza la fila afectada (al instante o en cuanto termina la comparación si todavía está en curso).
- **Cambios externos**: si otro programa modifica un archivo local abierto, al volver a su pestaña se muestra un aviso que pregunta si quieres **recargarlo desde el disco** o **mantener lo que tienes**. Al recargar solo se relee el lado que cambió, así que las ediciones sin guardar del otro lado se conservan.

## 🗄️ Database Compare

El comparador de bases de datos se abre desde la barra superior y permite:

- **Conexiones**: PostgreSQL, MySQL/MariaDB y SQLite, con perfiles guardados, contraseñas en el llavero del sistema y túnel SSH opcional. Las conexiones de lectura se abren en modo de solo lectura y con la zona horaria en UTC.
- **Esquema**: DDL canónico lado a lado, con detección de tipos unsigned, identidades, columnas generadas, collations, CHECK, claves, índices funcionales/parciales/INCLUDE y acciones referenciales.
- **Datos**: comparación en *streaming* con clave única, modo exacto de multiconjunto o checksum probabilístico. Las diferencias se guardan en un almacén SQLite temporal para que la grilla, los filtros y los contadores no crezcan en RAM.
- **Filtros**: columnas incluidas/excluidas, espacios finales, BLOB (excluir, tamaño, hash o contenido), clave manual y `WHERE` independiente por lado con parámetros SQL.
- **Consultas**: comparación de dos `SELECT` independientes; se ejecutan en conexiones de solo lectura y se aplican la clave, el modo y los filtros del plan.
- **Script SQL**: DDL + DML incremental escrito a archivo, con vista previa, dry-run cuando el motor lo permite y clasificación de riesgo (no destructiva, potencialmente destructiva, destructiva o manual).
- **Aplicación segura**: las operaciones destructivas requieren autorización explícita; se informa de la sentencia fallida, de las operaciones completadas y del estado real de rollback (nunca se promete rollback en MySQL tras DDL implícito).
- **Informes**: exportación HTML, CSV o JSON desde el almacén temporal, con fecha, motores, esquemas, tablas, estadísticas, diferencias, advertencias y opciones.

Los esquemas, tablas, filtros, reglas por tabla y resultados recientes se guardan en los workspaces; las contraseñas nunca se escriben en ellos.

### Administrar conexiones

El botón **Administrar conexiones** abre una ventana modal con el diseño estándar de la aplicación, dividida en dos paneles:

- **Panel izquierdo**: buscador y lista de conexiones guardadas. Cada fila muestra el nombre y un subtítulo con el motor y el destino (la ruta del archivo en SQLite o el host en PostgreSQL/MySQL/MariaDB). Al abrir la ventana se selecciona automáticamente la primera conexión.
- **Panel derecho**: ficha de la conexión seleccionada con su nombre y una insignia del motor. La sección **CONEXIÓN** muestra los datos del perfil (archivo y tiempo de espera en SQLite; host, puerto, base de datos, usuario, SSL, tiempo de espera, charset si está configurado y túnel SSH en PostgreSQL/MySQL/MariaDB). La sección **ESTADO** indica si la conexión está **Sin verificar**, **Probando**, **Conexión verificada** (con la versión del servidor) o con **Error de conexión**.
- **Acciones**: **Probar conexión**, **Editar…** y **Eliminar** (con confirmación en línea). En **Usar en:**, **Izquierda** y **Derecha** cargan el perfil en el lado correspondiente para comparar esquema y datos. El pie muestra el contador de conexiones, **Nueva conexión…** y **Cerrar**.

## 🔬 Herramientas de comparación

- **Herramientas → Comparar binarios (hexadecimal)**: offsets, hex y ASCII, lectura por bloques, navegación entre diferencias y tamaños.
- **Herramientas → Comparar imágenes**: vista lado a lado, zoom sincronizado, superposición con opacidad, mapa de diferencias y metadatos; decodificación limitada para controlar la memoria.
- **Diff semántico**: además de JSON/YAML/TOML/CSV/TSV, la vista de archivos reconoce XML, HTML, INI, `.properties`, Markdown y SQL. La vista textual sigue disponible y los errores de parseo se muestran en lugar de ocultarse.

## 🛡️ Seguridad

- Las contraseñas nunca se guardan en el archivo de sesiones: solo en el llavero del sistema y únicamente si lo pides.
- En SFTP se verifica la clave del servidor contra `~/.ssh/known_hosts` (los servidores nuevos se aceptan y se registran la primera vez).
- FTP no cifra la conexión; usa SFTP cuando puedas.
- Reemplazar archivos al copiar es definitivo; solo los guardados desde la vista de un archivo se pueden deshacer.

## 📚 Documentación

- `docs/DB_DIFF_SPEC.md`: arquitectura y algoritmos de Database Compare.
- `docs/PERFORMANCE.md`: benchmarks reproducibles de archivos y bases de datos.
- `PACKAGING.md`: instaladores, firmas, requisitos y CI de release.
- `CHANGELOG.md`: cambios por versión.

## 📄 Licencia

MIT. Consulta el archivo `LICENSE`.