# Changelog

Todos los cambios relevantes de Mirror Mirror se documentan en este archivo.

El formato sigue [Keep a Changelog](https://keepachangelog.com/es-ES/1.0.0/)
y el proyecto usa versionado por releases de GitHub (etiquetas `v*`).

## [Sin publicar]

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