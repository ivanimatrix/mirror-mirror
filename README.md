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
- Menú **Ayuda** con los **atajos de teclado** y la información de la versión del programa.
- La lista de carpetas distingue con otro color y otro icono los archivos que **solo difieren en metadatos** (fecha o permisos) o **solo en saltos de línea**.
- En la vista de archivo: **Buscar** e **Ir a línea** en cada lado (los dos archivos se desplazan juntos), y los controles de cada archivo están en su propio panel.
- Tema claro y oscuro.
- **Carga optimizada**: las dos carpetas se listan en paralelo, los archivos locales se comparan en paralelo leyendo cada uno una sola vez, las conexiones a servidores se establecen a la vez y los dos archivos de una comparación se cargan simultáneamente sin calcular el resaltado. La escritura no bloquea la interfaz: el texto se actualiza al instante y las diferencias se recalculan al hacer una pausa.

## Descargar

Ve a la sección **Releases** del repositorio y descarga el archivo de tu sistema:

| Sistema | Archivo |
|---|---|
| Linux (x86_64) | `mirror-mirror-<versión>-linux-x86_64.tar.gz` |
| macOS (Apple Silicon: M1, M2…) | `mirror-mirror-<versión>-macos-arm64.tar.gz` |
| macOS (Intel) | `mirror-mirror-<versión>-macos-x86_64.tar.gz` |
| Windows (x86_64) | `mirror-mirror-<versión>-windows-x86_64.zip` |

Cada archivo trae su `.sha256` para verificar la descarga.

### Linux

```bash
tar xzf mirror-mirror-*-linux-x86_64.tar.gz
cd mirror-mirror-*-linux-x86_64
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

Descomprime y ejecuta `mirror-mirror`. Los binarios **no están firmados**, así que macOS puede bloquearlos la primera vez:

```bash
xattr -d com.apple.quarantine ./mirror-mirror
```

o abre con clic derecho → **Abrir**.

### Windows

Descomprime el `.zip` y ejecuta `mirror-mirror.exe`. El ejecutable se compila con el runtime de C estático, así que **no hace falta instalar Visual C++ Redistributable ni ningún instalador**.

#### Si aparece SmartScreen

Es probable que la primera vez Windows muestre **«Windows protegió tu PC»** (o **«Aplicación no reconocida»**). Ocurre con ejecutables que aún no tienen firma de código o que todavía no tienen reputación; no significa por sí solo que el archivo sea peligroso.

1. **Comprueba primero la descarga.** En la página del release de GitHub descarga también el archivo `.sha256` y compara el hash en PowerShell:
   ```powershell
   Get-FileHash .\mirror-mirror-*-windows-x86_64.zip -Algorithm SHA256
   Get-Content .\mirror-mirror-*-windows-x86_64.zip.sha256
   ```
   Los dos valores deben coincidir. Si no coinciden, **no ejecutes el archivo** y vuelve a descargarlo desde la página oficial del release.
2. Descomprime el `.zip`.
3. Ejecuta `mirror-mirror.exe`. En el aviso de SmartScreen pulsa **Más información** y luego **Ejecutar de todos modos** (*More info → Run anyway*).
4. Si el release está firmado, en las propiedades del `.exe` aparecerá un fabricante reconocido. Puedes comprobarlo con:
   ```powershell
   Get-AuthenticodeSignature .\mirror-mirror.exe | Format-List Status, SignerCertificate
   ```

Descarga siempre los binarios desde la sección **Releases** de este repositorio. No ejecutes copias recibidas por otros medios. Si el hash no coincide, no continúes.

Los releases pueden ir firmados o sin firmar según se haya configurado la firma; consulta **Firma para Windows** en la sección de publicación. La firma elimina el «editor desconocido», aunque SmartScreen puede seguir avisando hasta que el certificado gane reputación.

## Uso

```bash
mirror-mirror                         # abre la ventana
mirror-mirror carpeta_izq carpeta_der # compara dos carpetas al abrir
```

- **Clic** selecciona, **Ctrl+clic** suma, **doble clic** abre las diferencias de un archivo, **clic derecho** copia al otro lado.
- **F5** repite la comparación.
- En la vista de un archivo: **haz clic en el texto y escribe** directamente; el cursor, la selección con arrastre o Mayús+clic, Copiar/Cortar/Pegar y las flechas funcionan como en un editor. Intro parte la línea y Retroceso al principio la une con la anterior.
- En el texto, **doble clic** elige la palabra bajo el cursor. **Clic en el margen** (número de línea) o **Ctrl+clic** elige filas completas para pasarlas al otro lado, y **doble clic en el margen** elige el bloque entero. Los botones centrales **→ / ←** pasan el bloque completo.
- **↑ Anterior / ↓ Siguiente** (o **F4** / **Mayús+F4**, **Alt+↓** / **Alt+↑**) recorren las diferencias de un archivo desplazando la vista; la diferencia actual se enmarca en naranja y el contador indica «Diferencia 3 de 12». Al llegar a la última, vuelve a la primera.
- **Ver: Todo el código / Solo diferencias** cambia lo que se muestra. En «Solo diferencias» las líneas iguales se agrupan en una barra «⋯ N líneas iguales»; un clic la despliega. La edición funciona igual en ambos modos. Al pasar cambios, las líneas pasadas se marcan en turquesa y siguen visibles.

## Sesiones

Una **sesión** guarda la comparación completa: los dos lados (carpetas locales o servidores SFTP/FTP), la rama de git abierta en solo lectura en cada uno, y las opciones «Solo diferencias» y «Verificar contenido remoto».

Para guardar una sesión, deja los dos lados como los quieres, escribe un nombre en el campo **Sesión** y pulsa **Guardar sesión**. Para usarla, elígela en la lista: se restauran las dos carpetas y se compara sola. Si guardas con el mismo nombre, se actualiza.

Si un lado es remoto y marcaste «Recordar contraseña», esta se guarda en el llavero del sistema al guardar la sesión y se rellena al cargarla; si no, hay que escribirla.

Los datos están en `~/.config/cotejo/sessions.json` (en Windows, `%APPDATA%\cotejo`; en macOS, `~/Library/Application Support/cotejo`) y no contienen contraseñas. La carpeta de datos conserva el nombre original `cotejo` para no perder las sesiones y contraseñas ya guardadas.

## Sitios remotos

En el menú **Administrar sitios** → **Agregar sitio…** se guarda un servidor (nombre, protocolo SFTP o FTP, host, puerto, usuario, autenticación y carpeta remota). **Administrar sitios…** permite editarlos, borrarlos o cargarlos en el lado izquierdo o derecho; también se cargan desde el menú **Sitios** de cada lado. Al cargar un sitio se lista su contenido de inmediato (si falta la contraseña, escríbela y pulsa **Listar**).

Los sitios se guardan en `sites.json`, sin contraseñas. Si marcas «Guardar la contraseña en el llavero del sistema», va al llavero.

## Estados en la lista de carpetas

| Icono | Color | Significado |
|---|---|---|
| ≠ | ámbar | el contenido es distinto |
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
- Las opciones comunes (deshacer/rehacer, ver, navegar entre diferencias, igualar saltos de línea) están arriba; las de cada archivo (guardar, buscar, ir a línea, pasar las líneas elegidas, copiar el otro archivo, metadatos) en su panel.
- Los cambios de una pestaña no se pierden al volver a la lista, y al guardar desde una pestaña la comparación de carpetas se actualiza sola al volver a ella.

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

## Publicar una versión

El workflow de `.github/workflows/release.yml` compila para Linux, macOS (ARM e Intel) y Windows en cada subida a `main` y en cada Pull Request. Al subir una etiqueta que empiece por `v`, además publica un release con los binarios:

```bash
git tag v0.1.0
git push origin v0.1.0
```

### Firma para Windows (SmartScreen)

Windows decide si muestra el aviso «Windows protegió tu PC» según la **firma Authenticode** del `.exe` y su reputación. Un `.sha256` sirve para comprobar que la descarga no se corrompió, pero **no identifica al fabricante**: para eso hay que firmar el ejecutable.

Si todavía no has configurado un certificado, los `.exe` del release se publican **sin firmar** y SmartScreen puede mostrar el aviso; es lo esperado y los usuarios pueden verificar el `.sha256`. Para firmar automáticamente, el workflow ya incluye el paso con `signtool` y **se salta sin fallar** si no hay certificado configurado. Para activarlo:

1. Consigue un certificado de **Code Signing** (no sirve uno de TLS/SSL). Los certificados nuevos suelen tener la clave privada en hardware/HSM; si tu proveedor no te da un `.pfx`, usa una de las alternativas de más abajo.
2. Convierte el `.pfx` a base64 y guárdalo como secretos del repositorio (**Settings → Secrets and variables → Actions**):
   - `WINDOWS_PFX_BASE64`: el `.pfx` en base64.
   - `WINDOWS_PFX_PASSWORD`: la contraseña del `.pfx`.

   En Linux/macOS:
   ```bash
   base64 -w0 certificado.pfx > certificado.pfx.b64
   ```
   En Windows (PowerShell):
   ```powershell
   [Convert]::ToBase64String([IO.File]::ReadAllBytes("certificado.pfx")) | Set-Clipboard
   ```
3. Vuelve a lanzar el workflow. El `.exe` se firma y se verifica antes de empaquetarlo.

Alternativas recomendadas si no tienes certificado propio:

- **SignPath Foundation** (gratis para proyectos open source): solicita el alta en <https://signpath.org/apply>. Tras la aprobación, instala su GitHub App, crea un proyecto/política de firma y añade el secreto `SIGNPATH_API_TOKEN` y la variable `SIGNPATH_ORGANIZATION_ID`. Después se sube el `.exe` sin firmar como artefacto y se firma con `signpath/github-action-submit-signing-request`; los slugs los muestra SignPath al crear el proyecto. Es la opción más sencilla para un repositorio público y evita gestionar la clave privada.

  Esquema del paso (sustituye al paso PFX):
  ```yaml
  - name: Subir el .exe sin firmar
    id: upload-unsigned
    uses: actions/upload-artifact@v4
    with:
      name: windows-unsigned
      path: target/x86_64-pc-windows-msvc/release/mirror-mirror.exe

  - name: Firmar con SignPath
    uses: signpath/github-action-submit-signing-request@v3
    with:
      api-token: ${{ secrets.SIGNPATH_API_TOKEN }}
      organization-id: ${{ vars.SIGNPATH_ORGANIZATION_ID }}
      project-slug: mirror-mirror
      signing-policy-slug: release-signing
      github-artifact-id: ${{ steps.upload-unsigned.outputs.artifact-id }}
      output-artifact-directory: signed
  ```
  Luego se empaqueta `signed/mirror-mirror.exe` en el `.zip`.
- **Azure Trusted Signing**: servicio de Microsoft con HSM gestionado, integrable con GitHub Actions mediante `azure/trusted-signing-action`. Requiere cuenta de Azure y validación de la organización.
- **Certificado EV/OV con HSM en la nube**: DigiCert KeyLocker, SSL.com eSigner, etc. Se integra en CI con sus herramientas; no necesitas exportar la clave.

Notas importantes:

- La firma evita el «editor desconocido», pero **SmartScreen puede seguir avisando al principio** hasta que el certificado gane reputación con las descargas. Ningún certificado garantiza desaparecer del aviso desde el primer día.
- Firma siempre el `.exe` **antes** de crear el `.zip` (el workflow ya lo hace así).
- El `.exe` de Windows también se compila con `+crt-static` (`.cargo/config.toml`), así que no depende de `VCRUNTIME140.dll` ni del instalador de Visual C++ Redistributable.
- Para comprobar la firma de una descarga en Windows:
  ```powershell
  Get-AuthenticodeSignature .\mirror-mirror.exe | Format-List Status, SignerCertificate
  ```

## Seguridad

- Las contraseñas nunca se guardan en el archivo de sesiones: solo en el llavero del sistema y únicamente si lo pides.
- En SFTP se verifica la clave del servidor contra `~/.ssh/known_hosts` (los servidores nuevos se aceptan y se registran la primera vez).
- FTP no cifra la conexión; usa SFTP cuando puedas.
- Reemplazar archivos al copiar es definitivo; solo los guardados desde la vista de un archivo se pueden deshacer.

## Licencia

MIT. Consulta el archivo `LICENSE`.
