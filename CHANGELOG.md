# Changelog

Todos los cambios relevantes de Mirror Mirror se documentan en este archivo.

El formato sigue [Keep a Changelog](https://keepachangelog.com/es-ES/1.0.0/)
y el proyecto usa versionado por releases de GitHub (etiquetas `v*`).

## [1.0.9] - 2026-12-31

### Añadido

- **Fila fija de controles globales**: tema, densidad, preferencias y ayuda viven en una barra propia por encima de las pestañas y permanecen visibles aunque la tira de pestañas se desplace o se recorte.
- **Desplazamiento horizontal de pestañas con flechas fijas a la derecha**: cuando las pestañas no caben aparecen `◀` y `▶` en una zona reservada en el extremo derecho de la barra, separadas de la tira por un divisor vertical; se atenúan al alcanzar cada extremo y el desplazamiento se reinicia cuando todas caben.
- Traducciones al inglés, francés y portugués de las acciones para desplazar pestañas.

### Cambiado

- **Filtrado de carpetas en dos pasadas O(n)**: los filtros de fila, la búsqueda, «Solo diferencias», las exclusiones manuales, `.gitignore` y el filtro por lado se evalúan primero; después se conservan solo las carpetas con descendientes visibles (o las realmente vacías en vista normal).
- **Las entradas excluidas dejan de contar como diferencias**: ya no marcan `has_diff` en sus carpetas ni entran en el conjunto de diferencias de contenido, evitando filas inconsistentes al refrescar.
- La versión pasa a `1.0.9` en `Cargo.toml`, `Cargo.lock` y la metadata de empaquetado.

### Corregido

- Las flechas de desplazamiento de pestañas ya no se mezclan ni se solapan con las pestañas; la flecha izquierda queda dentro de la interfaz y ambas permanecen juntas a la derecha.
- Las carpetas que se quedan sin archivos visibles tras aplicar filtros o exclusiones se ocultan automáticamente, sin afectar a las carpetas realmente vacías cuando no hay filtros activos.
- El desplazamiento horizontal de pestañas se recalcula y se limita al ancho real disponible, incluyendo la zona de las flechas.

## [1.0.8] - 2026-12-30

### Añadido

- **Exclusión manual de archivos y carpetas**: nueva acción **Excluir…** en el menú contextual de la tabla de comparación que oculta el archivo o la carpeta (con todo su contenido) de ambos paneles sin borrar nada del disco y sin relanzar la comparación. La ventana **Exclusiones** incorpora la sección de rutas excluidas con **Incluir de nuevo** para restaurarlas al instante desde la caché. Las exclusiones se conservan durante el escaneo y el refresco, y se guardan en sesiones y workspaces.
- **Codificaciones de texto**: detección de UTF-8, UTF-8 con BOM, ISO-8859-1 (Latin-1), Windows-1252 y UTF-16 LE/BE. Los archivos no UTF-8 se decodifican sin pérdida, se pueden editar y guardar conservando su codificación original o convirtiéndola desde los metadatos; si algún carácter no se puede representar en la codificación elegida se avisa y no se guarda. Los archivos binarios con bytes NUL siguen sin vista de texto.
- **Comparación concurrente y priorizada**:
  - conexión y listado en paralelo de ambos lados;
  - verificación local en un pool acotado de hilos (1–8) con cola dinámica de prioridades;
  - verificación remota con un pool acotado de conexiones reutilizadas que parte de la conexión ya abierta: hasta 4 conexiones en SFTP con un solo lado remoto y 2 por lado en SFTP+SFTP o FTP/FTPS, ajustadas según tráfico, CPUs y tamaño de archivo, con caída a modo secuencial si el servidor rechaza sesiones adicionales;
  - abrir una carpeta o un archivo pendiente, o hacer doble clic en una carpeta del árbol, adelanta su verificación; hacer doble clic en una carpeta del árbol antes de comparar lanza la comparación en segundo plano;
  - la interfaz procesa los resultados con un presupuesto por fotograma y aplica las actualizaciones de filas en O(1).

### Cambiado

- **Menos lecturas remotas**: los archivos con diferencias reutilizan los bytes ya descargados para evaluar las exclusiones por diferencias; si los tamaños difieren no se lee el contenido salvo que las exclusiones lo requieran.
- **Sesiones y workspaces**: guardan y restauran las exclusiones manuales, las exclusiones por diferencias de cada panel y todas las opciones de comparación.
- La versión pasa a `1.0.8` en `Cargo.toml`, `Cargo.lock` y la metadata de empaquetado.

### Corregido

- **Guardar archivos durante la comparación de carpetas**: las pestañas de archivo ya no se bloquean mientras el escaneo general sigue en curso. Se permite editar, fusionar, descartar, deshacer guardado y **guardar cambios** (botón y `Ctrl+S`) sin esperar a que termine la comparación; el refresco de la fila afectada se encola y se aplica automáticamente al finalizar el escaneo.
- **Exclusiones por diferencias al cargar una sesión**: `load_session` ahora restaura `diff_exclusions_l` y `diff_exclusions_r`, que antes se guardaban pero no se aplicaban.
- Las rutas excluidas manualmente no reaparecen al llegar el listado o las actualizaciones progresivas de una comparación en curso.

## [1.0.7] - 2026-12-28

### Corregido

- **i18n: Corrección de fallbacks en archivos de traducción**: se completaron las traducciones en los archivos `assets/i18n/{en,fr,pt}.json`. Aproximadamente 160-220 keys ahora tienen traducciones válidas en lugar de fallbacks en español. Se integraron traducciones de las fuentes `trans_part{1,2,3}.py` y `merged_full_merged.json`.
- La versión pasa a `1.0.7` en `Cargo.toml`, `Cargo.lock` y la metadata de empaquetado.

## [1.0.6] - 2026-12-27

### Añadido

- **Autocompletado de carpetas en una única barra de ruta por panel**: sugerencias exclusivamente de carpetas, locales o remotas, con navegación por teclado (`Tab`, `↑`/`↓`), selección con clic o `Enter` y ruta alineada a la izquierda. Al elegir una carpeta se lista o se relanza la comparación al instante.
- **Historial, refresco y exploración en la barra de ruta**: las flechas `←`/`→` recorren el historial, `↻` refresca el listado o la comparación y `Examinar…` abre el selector local o el explorador remoto.

### Cambiado

- **Panel de cada lado simplificado**: se eliminan los campos de ruta duplicados y los botones `Listar`, `Navegar…` y `Examinar…` del panel superior; el desplegable **Lugares** y las credenciales remotas quedan conectados a la barra de ruta retenida.
- **Barra de rutas más ancha y siempre visible**: ocupa todo el ancho disponible de cada lado y se muestra también antes de comparar y en modo árbol.
- La versión pasa a `1.0.6` en `Cargo.toml`, `Cargo.lock` y la metadata de empaquetado.

## [1.0.4] - 2026-12-24

### Añadido

- **Conectores de bloques movidos para cualquier longitud**: una única cinta morada conecta origen y destino en **Side-by-Side**, recortando cada extremo a su porción visible aunque el bloque supere el viewport o partes queden fuera de pantalla. Si un extremo está oculto, la insignia clicable `[Moved …]` permite saltar a él.
- **Detección de movimientos difusos largos**: se elimina el límite de 64 líneas y se conserva el desplazamiento exacto de cada fila dentro del bloque; la similitud se corta en cuanto no puede alcanzar el umbral para no penalizar archivos grandes.
- **Contraste adaptativo en modo oscuro**: el texto con sintaxis, los números de línea, los signos y el texto ajustado con Wrap se adaptan al fondo real de la fila; el resaltado intralínea y la trama de líneas ausentes son más suaves.
- *
## [1.0.5] - 2026-12-24

### Añadido

- **Autocomplete de ruta en modo comparación**: sugerencias de carpetas locales basadas en el prefijo tecleado, con navegación por teclado y selección con Enter o clic
- **Soporte de búsqueda remota**: sugerencias de SFTP/FTP y refs de Git en segundo plano
- **Corrección de prueba**: `app.autostart = false` para evitar que la exploración en segundo plano bloquee `maybe_autocompare`
- **Nuevos tipos y funciones de edición de ruta** en `src/app/path_edit.rs` con visibilidad `elide` y sintaxis corregida
- **Detección de cambios externos** en modo edición que conserva el valor original al entrar en modo edición
- **Navegación por teclado** (Tab, flechas) para edición de rutas en cabeceras de comparación
- README.md documentado con navegación inline con Tab y flechas
- Etiqueta `v1.0.5` creada con actualizaciones de Cargo y configuración de GitHub Actions*Pruebas**: cobertura de contraste oscuro, bloques movidos largos y difusos, cintas parcialmente visibles y movimientos donde el destino queda por encima del origen.

### Cambiado

- **Colores del diff oscuro**: las filas modificadas pasan del ámbar/marrón a un azul frío más agradable; fondos de altas, bajas y modificaciones, resaltado de palabra y marcadores de diferencia se ajustan para no competir con el código.
- **Geometría de las cintas moradas**: se dibuja una sola cinta por bloque movido y se optimiza su cálculo usando la geometría visible y búsquedas sobre filas ordenadas.
- La versión pasa a `1.0.4` en `Cargo.toml`, `Cargo.lock` y la metadata de empaquetado.

### Corregido

- Las cintas moradas de bloques movidos grandes ya no se duplican ni dibujan curvas gigantes hacia filas lejanas; terminan en el panel que corresponde y quedan bien definidas al hacer scroll o activar Wrap.
- Los bloques movidos multilínea enlazan cada fila con su homóloga del bloque opuesto, corrigiendo cintas desalineadas y destinos incorrectos.
- Los bloques movidos con cambios pequeños y más de 64 líneas vuelven a detectarse.
- El texto y los marcadores del diff oscuro dejan de perder contraste sobre fondos rojos, verdes y azules.

## [1.0.3] - 2026-12-23

### Añadido

- **Abrir archivos durante la comparación de carpetas**: tras mostrarse el listado inicial, ya se puede hacer **doble clic** en un archivo (o usar **Enter** / **Ver diferencias**) para abrir su pestaña de comparación aunque la verificación progresiva del contenido siga en curso. Los orígenes de la comparación se fijan al recibir el listado, sin esperar a que termine la revisión general, y la fila se actualiza cuando finaliza.

### Cambiado

- La versión pasa a `1.0.3` en `Cargo.toml`, `Cargo.lock` y la metadata de empaquetado.

## [1.0.2] - 2026-12-23

### Cambiado

- **Administrar conexiones**: rediseño completo de la ventana modal para seguir el sistema de diseño de la aplicación (`show_ide_modal` y `ThemePalette`):
  - panel izquierdo con buscador y lista de conexiones que muestra el nombre, el motor y el destino; la primera conexión se selecciona automáticamente;
  - panel derecho con cabecera (nombre e insignia del motor), sección **CONEXIÓN** en dos columnas (archivo y tiempo de espera en SQLite; host, puerto, base de datos, usuario, SSL, tiempo de espera, charset y túnel SSH en PostgreSQL/MySQL/MariaDB) y sección **ESTADO** con indicadores visuales para conexión sin verificar, en prueba, verificada o con error;
  - acciones **Probar conexión**, **Editar…** y **Eliminar** con confirmación en línea, selector **Usar en: Izquierda / Derecha** y nota informativa;
  - pie fijo con contador de conexiones, **Nueva conexión…** y **Cerrar**.
- Nuevo método `DbProfile::summary_subtitle()` para generar el subtítulo «Motor · destino» de la lista de conexiones.
- La versión pasa a `1.0.2` en `Cargo.toml`, `Cargo.lock` y la metadata de empaquetado.

## [1.0.1] - 2026-12-22

### Añadido

- **Instalación por usuario en Windows (LOCALAPPDATA)**:
  - El instalador Inno Setup ahora instala en `%LOCALAPPDATA%\Programs\MirrorMirror` en lugar de `Program Files`, eliminando la necesidad de privilegios de administrador.
  - Nuevo instalador con `PrivilegesRequired=lowest`: nunca pide UAC.
  - Accesos directos creados en el Menú Inicio y Escritorio del usuario actual.
- **Migración automática desde Program Files**:
  - Si la aplicación detecta que está instalada en `Program Files` (instalación antigua), la actualización migra automáticamente la instalación a `%LOCALAPPDATA%\Programs\MirrorMirror`.
  - Copia el nuevo ejecutable y archivos auxiliares (icono, etc.).
  - Crea/actualiza accesos directos en Menú Inicio y Escritorio.
  - Registra entrada en **Apps & features** (HKCU\Uninstall) para desinstalación limpia.
  - Lanza la nueva versión y cierra la antigua de forma transparente.

### Cambiado

- La versión pasa a `1.0.1` en `Cargo.toml`, `Cargo.lock` y la metadata de empaquetado.
- Actualizaciones en Windows: ahora son silenciosas y sin permisos de admin para instalaciones nuevas y migradas.

### Corregido

- Error "Acceso denegado" al actualizar en Windows cuando la app estaba instalada en `Program Files` vía instalador anterior.

## [1.0.0] - 2026-12-22

### Añadido

- **Administrar sesiones**:
  - al hacer **clic en una sesión guardada** se muestra un panel de detalles
    con las rutas de ambos lados, si son carpetas **locales o remotas**
    (SFTP/FTP/FTPS), servidor y método de autenticación en conexiones
    remotas, y las ramas de git asociadas;
  - se muestran la **fecha de creación** y la **fecha de última modificación**
    de la sesión, además del resumen de opciones activas y exclusiones de
    texto y por diferencias;
  - la fecha de creación se conserva al actualizar o renombrar una sesión;
    las sesiones antiguas sin ese dato muestran su última modificación;
  - las tarjetas de la lista y la búsqueda usan la ruta remota real de las
    sesiones con servidores SFTP/FTP.
- En la comparación de ramas de git, la tarjeta de cada lado ofrece
  **Checkout de «rama» en la carpeta de trabajo** para cambiar la rama activa
  sin abandonar la comparación. Si hay cambios sin confirmar que se
  sobrescribirían, el checkout no toca nada y se muestra el motivo.

- **Exclusiones avanzadas (por diferencias)**:
  - nueva sección en *Exclusiones* para definir patrones literales o
    expresiones regulares que se aplican por lado (izquierda/derecha);
  - archivos donde **todas** las diferencias coinciden con los patrones
    configurados se ocultan de la comparación;
  - botones *«+ Añadir criterio»* y *«Limpiar todos»* para gestionar las
    reglas, con contadores visuales de criterios activos;
  - ventana de exclusiones reordenada con mejor alineación, distancia entre
    elementos y botones consistentes con el resto de la interfaz.

### Cambiado

- La versión pasa a `1.0.0` en `Cargo.toml`, `Cargo.lock` y la metadata de
  empaquetado.
- La ventana de administración de sesiones se dividió en componentes más
  pequeños y se optimizó el listado para evitar clones innecesarios.

### Corregido

- Alineación y espaciado del panel de exclusiones: los botones, campos y
  contadores ahora están correctamente alineados sin solapamientos,
  y el diseño respeta el patrón modal estándar de la aplicación.
- Las sesiones con servidores remotos muestran su carpeta remota en la lista
  y en los detalles, en lugar de una ruta local vacía.

## [0.9.7] - 2026-12-14

### Añadido

- **Comparación entre ramas de git**:
  - nuevo diálogo «Comparar ramas…» que valida que la carpeta sea un
    repositorio y compara la misma carpeta en dos ramas locales;
  - las ramas de git pueden recibir copias y sincronizaciones: todos los
    cambios de una operación se agrupan en un único commit con mensaje
    editable;
  - si la rama de destino es la carpeta de trabajo, se rechaza la operación
    cuando hay cambios sin confirmar y, si está limpia, se actualizan los
    archivos tras confirmar.

### Cambiado

- Las ramas de git dejan de ser de solo lectura para copias y
  sincronizaciones: los cambios se aplican como commits sin alterar la carpeta
  de trabajo salvo que la rama sea la activa.
- La versión pasa a `0.9.7` en `Cargo.toml`, `Cargo.lock`, la metadata de
  empaquetado y los ejemplos de `PACKAGING.md`.

## [0.9.6] - 2026-12-14

### Añadido

- **Rediseño de la interfaz con estilo IDE**:
  - sistema de diseño centralizado con temas `Dark`/`Light` y densidades
    `Compacta`/`Equilibrada`/`Cómoda`, persistido en las preferencias;
  - barra de pestañas con indicador de acento, botón «+», cierre de pestañas y
    selectores de tema y densidad;
  - barras de herramientas, filtros, estado y minimapa renovados y coherentes
    entre la comparación de carpetas, archivos, bases de datos y sitios
    remotos;
  - panel lateral con árbol de trabajo unificado y tabla comparativa
    virtualizada;
  - ventanas modales y diálogos (preferencias, bóveda, sitios, conexiones,
    sincronización, búsqueda, ayuda y actualizaciones) con el mismo marco
    visual, tamaño fijo y sin animaciones.
- **Motor DiffView**:
  - algoritmos Histogram (predeterminado), Myers y Patience sobre `imara-diff`;
  - alineación global de líneas modificadas con costes de hueco y similitud de
    caracteres/tokens, anclajes y límites de tamaño;
  - detección de bloques movidos exactos, pequeños y difusos, recalculable sin
    repetir el diff;
  - resaltado intralínea multisegmento con tokenización, refinado y caché;
  - vistas Side-by-side, Unified e Inline con el mismo modelo de filas,
    selección, plegado de contexto y resaltado;
  - comparación asíncrona y cancelable para archivos grandes;
  - comparación estructural de JSON, YAML, TOML y XML como árbol de nodos, y
    comparación tabular de CSV/TSV por columnas clave, ambas de solo lectura;
  - visualización de espacios en blanco y flechas vectoriales de fusión.
- **Pruebas y benchmarks** del motor, alineación, intralínea, movimientos,
  vistas y comparación estructural/tabular.

### Cambiado

- Las acciones de fusión se agrupan en una barra única «Fusión», separada de
  las opciones de vista y edición: fusionar todo, fusionar selección y copiar
  el archivo completo en cada dirección.
- Los botones interactivos del diff (flechas de fusión, distintivos de bloques
  movidos y plegado de contexto) muestran cursor de mano y conservan ese cursor
  aunque el puntero esté sobre una fila de texto.
- La dependencia `similar` se actualiza a la versión 3.
- La versión pasa a `0.9.6` en `Cargo.toml`, `Cargo.lock`, la metadata de
  empaquetado y los ejemplos de `PACKAGING.md`.

### Corregido

- Los iconos de «Fusionar todo», «Fusionar selección» y «Fusión selección» se
  dibujaban como cuadros vacíos porque las fuentes de `egui` no incluían los
  glifos Unicode; ahora son flechas vectoriales.
- El cursor de texto del editor ya no pisa el cursor de mano de los botones
  superpuestos.

## [0.9.5] - 2026-12-10

### Añadido

- **Database Compare avanzado**:
  - modelo canónico ampliado con enteros unsigned, timestamps con/sin zona,
    identidades, columnas generadas, collations, CHECK, índices funcionales,
    parciales, expresiones, orden, método e INCLUDE;
  - comparación exacta de multiconjuntos en SQLite temporal y checksum
    probabilístico explícito;
  - filtros independientes por lado con parámetros SQL, selección de columnas,
    espacios finales, BLOB explícitos y consultas `SELECT` personalizadas;
  - reglas por tabla y sesiones guardadas en workspaces sin contraseñas;
  - informes HTML, CSV y JSON generados desde el almacén temporal.
- **Generación SQL incremental** a archivo con visor por líneas, guardado
  atómico y copia limitada; el DML se lee por lotes y no se acumula en RAM.
- **Aplicación segura**: plan DDL ordenado por dependencias, clasificación de
  riesgos, autorización adicional para operaciones destructivas y estados
  reales de rollback (incluido el caso de commits implícitos de MySQL).
- **Comparador de archivos**:
  - herramientas de comparación hexadecimal/ASCII y visual de imágenes;
  - XML, HTML, INI, `.properties`, Markdown y SQL en el diff semántico;
  - detección de renombrados/movimientos por tamaño + hash completo;
  - simulación de sincronización con selección de operaciones y renombrados.
- **CI y pruebas**: workflow de formato, check/tests/clippy en Linux, Windows y
  macOS; integración SQL real con PostgreSQL 16, MySQL 8, MariaDB 10.11 y un
  job con MySQL 5.7; benchmarks reproducibles de archivos, bases de datos y
  documentación de rendimiento.

### Cambiado

- El Data Diff ya no conserva todas las diferencias en `Vec`: usa un almacén
  SQLite temporal paginado, filtros indexados y limpieza al cancelar/cerrar.
- El resumen de checksum se presenta como probabilístico y nunca como prueba
  matemática de igualdad.
- La vista previa del plan DDL y el script ejecutado son el mismo texto.
- Los literales SQL ya no eliminan NUL ni sustituyen NaN/Infinity por NULL:
  devuelven error o usan representaciones explícitas según el motor.
- Los intérpretes de esquema marcan información no verificable en lugar de
  asumir igualdad (por ejemplo, MySQL 5.7 sin `check_constraints`).

### Corregido

- Verificación y aprobación de claves de host SSH, incluida la eliminación de
  una clave sin afectar al puerto 22.
- Escrituras de configuración, perfiles, workspaces, scripts y resultados
  mediante reemplazo atómico.
- FTPS explícito con `suppaftp`/`native-tls`; FTP sin cifrar se mantiene con
  advertencia.
- Cancelación de SQL entre sentencias y ejecución sobre una única conexión.
- Errores de introspección en MySQL 5.7 y dependencias de collation/expresiones
  que antes podían perderse.
- La actualización automática actualiza también los iconos de escritorio:
  `share/icons` y `.desktop` en Linux, `Contents/Resources` en macOS e
  `icon.ico` en Windows. La nueva versión repara el icono al arrancar, por lo
  que también se corrige una actualización hecha desde una versión anterior.

### Seguridad

- Contraseñas solo en el llavero del sistema; los workspaces e informes no
  contienen secretos.
- Conexiones de comparación en solo lectura y UTC.
- Operaciones destructivas de base de datos desactivadas por defecto y con
  autorización explícita.

## [0.9.4] - 2026-12-09

### Cambiado

- Icono de aplicación renovado con diseño flat moderno: ahora es un espejo
  circular con dos colores (azulado y verde) que representa la comparación. El
  espejo muestra un divisor central y detalles de cristal que simulan la reflexión.
  Se han actualizado todas las versiones PNG, el icono Windows (.ico) y el
  iconset para macOS.
- README actualizado con el nuevo icono de aplicación al inicio, descripción
  mejorada, tabla de características reorganizada y secciones de instalación
  más claras.

### Corregido

- Entrada de escritorio (`mirror-mirror.desktop`): restaurado el identificador
  de icono oficial `mirror-mirror`, corrigiendo el error de empaquetado en
  `appimagetool` y asegurando que los paquetes `.deb` y los menús de aplicaciones
  encuentren los iconos del tema instalados.
- Categorías del `.desktop`: eliminada la duplicación de categorías principales
  (`Utility` y `Development`), dejando `Utility;FileTools;GTK;`.
- CI de Linux: el empaquetado del AppImage toma el nombre del icono directamente
  del `.desktop` (en lugar de asumirlo), lo copia a la raíz del `AppDir` y a las
  carpetas `hicolor`; se valida la entrada de escritorio y se instala `appstreamcli`
  para los metadatos AppStream.
- Flatpak: la entrada exportada usa el app-id como `Icon=` para que coincida con
  los iconos que Flatpak exporta.
- Versión: se usa `0.9.4` en lugar de `0.9.3.1`. Cargo exige versiones SemVer de
  tres componentes, por lo que `0.9.3.1` impedía compilar todas las plataformas
  en CI. `Cargo.lock` se sincroniza con la nueva versión para `--locked`.

## [0.9.3] - 2026-12-09

### Añadido

- Botón con icono de carpeta en la barra de pestañas para volver a la
  comparación de carpetas desde una comparación de archivos.
- Diálogo de confirmación al cambiar de vista cuando hay pestañas con cambios
  sin guardar: muestra los archivos afectados y en qué lado están modificados,
  y permite **Guardar y continuar**, **Descartar y continuar** o **Cancelar**.
- La versión del motor de base de datos se muestra al probar una conexión, en
  la ficha de cada conexión guardada y en la cabecera de la comparación de
  esquemas y de datos, junto a cada lado.

### Cambiado

- Al cambiar a la comparación de bases de datos se cierran todas las pestañas
  de comparación de archivos y se ocultan la barra de pestañas y el botón de
  Carpetas, dejando únicamente la vista de base de datos.
- El cambio inverso, de la comparación de bases de datos a la de carpetas,
  aplica el mismo cierre de pestañas y restaura la vista de carpetas.
- La pestaña de Carpetas muestra solo el icono centrado, sin texto, para evitar
  que el nombre se superponga con el icono.
- Todas las ventanas y diálogos se abren con un tamaño fijo y sin animación de
  aparición, cierre ni cambio de tamaño.
- Al guardar cambios de una comparación de archivos, la comparación de carpetas
  actualiza en segundo plano solo la fila del archivo afectado (y el estado de
  sus carpetas), sin volver a escanear ambos lados.
- La metadata de ambos archivos queda dentro de una única sección «Metadatos y
  saltos de línea», con una sola acción para desplegar o colapsar los dos
  lados a la vez.

### Corregido

- Es posible regresar a la comparación de carpetas después de abrir una
  comparación de archivos en su propia pestaña.
- Guardar cambios antes de cambiar de vista conserva el respaldo de cada
  escritura para poder deshacerla con «Deshacer guardado».
- «Administrar sesiones» ya no se anima al abrirse: el tamaño es fijo y las
  animaciones de egui quedan desactivadas.