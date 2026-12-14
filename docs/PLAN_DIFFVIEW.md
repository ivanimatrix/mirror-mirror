# Mirror Mirror — Plan de mejoras del motor DiffView

## 1. Objetivo

Mejorar la precisión, rendimiento y presentación de las diferencias entre archivos, manteniendo la arquitectura actual de Mirror Mirror y su interfaz basada en Rust + egui.

El resultado debe ofrecer:
- Comparaciones de texto más precisas.
- Mejor alineación de líneas modificadas.
- Resaltado intralínea real, incluso con múltiples cambios en una misma línea.
- Detección de bloques movidos más completa.
- Vistas Side-by-side, Unified e Inline consistentes.
- Comparación estructural para formatos compatibles.
- Comparación tabular real para CSV.
- Buen rendimiento con archivos grandes.
- Compatibilidad con las funciones actuales de edición, selección, combinación y navegación.

## 2. Reglas obligatorias

1. Antes de modificar, analizar la implementación completa y sus dependencias.
2. Reutilizar componentes y dependencias existentes siempre que sea posible.
3. Mantener `egui` y la arquitectura general del proyecto.
4. No eliminar ni degradar funcionalidades existentes.
5. No reemplazar indiscriminadamente el motor actual.
6. Mantener compatibilidad con edición, undo/redo, selección, merge, búsqueda, navegación y scroll.
7. Evitar copias innecesarias de archivos y estructuras grandes.
8. No introducir dependencias nuevas sin justificar su necesidad.
9. No implementar algoritmos costosos sin límites de tamaño y estrategias alternativas.
10. Mantener el código modular, legible y testeable.
11. No modificar módulos ajenos al objetivo salvo que sea estrictamente necesario.
12. No simular resultados: ejecutar pruebas y compilación reales cuando el entorno lo permita.

## 3. Fase 1 — Mejorar el motor de comparación

Archivo principal: `src/diffview/engine.rs`.

### 3.1. Algoritmos de comparación

Mantener `imara-diff` como motor principal.

Implementar una estrategia configurable:
- Histogram: algoritmo predeterminado actual.
- Myers: alternativa para comparaciones generales.
- Patience: alternativa para refactorizaciones y bloques reordenados, reutilizando `similar` si resulta adecuado.

No cambiar automáticamente el algoritmo predeterminado sin benchmarks que demuestren una mejora.

La selección debe estar desacoplada del alineamiento y de la presentación.

### 3.2. Mejorar alineamiento de líneas modificadas

Revisar `align_changed()`, `line_similarity()` y `emit_gap()`.

Problemas que deben resolverse:
- El alineamiento actual es voraz.
- Los bloques restantes pueden emparejarse por posición aunque las líneas no tengan relación semántica.
- La similitud basada únicamente en Levenshtein puede producir asociaciones incorrectas.
- Los bloques grandes pueden generar demasiadas comparaciones.

Implementar:
- Alineamiento global o semiglobal dentro de cada bloque modificado.
- Anclajes para líneas idénticas.
- Similitud basada en tokens como criterio complementario.
- Costes diferenciados para modificación, inserción y eliminación.
- Umbrales configurables internamente.
- Límites de tamaño y estrategia de fallback para bloques grandes.

No usar matrices ilimitadas O(n*m). La solución debe controlar memoria y tiempo.

Resultado esperado: las líneas de ambos archivos deben quedar emparejadas según su relación real y no simplemente por posición.

### 3.3. Mejorar detección de bloques movidos

Revisar `detect_moved_blocks()`.

Mantener la detección exacta actual como primera etapa.

Ampliar progresivamente para:
- Detectar bloques de una o dos líneas.
- Detectar bloques movidos con pequeñas modificaciones.
- Evitar falsos positivos en líneas repetidas.
- Identificar movimientos ambiguos y no marcarlos como seguros.
- Mantener referencias entre origen y destino.

Separar la detección de movimientos del cálculo principal del diff si esto permite recalcularla independientemente.

Corregir el botón `Detect Moved`: actualmente cambia el estado y ejecuta `rebuild_view()`, pero la detección se realiza durante `recompute()`. Debe actualizar realmente los resultados cuando se activa o desactiva.

Preservar, cuando sea posible, scroll y selección al recalcular.

## 4. Fase 2 — Resaltado intralínea

Archivos principales:
- `src/diffview/paint_helpers.rs`
- `src/diffview/paint.rs`

Reemplazar el actual `intra_line_range()`, que solamente detecta un prefijo y sufijo común y devuelve un único intervalo.

Implementar un sistema de múltiples segmentos de diferencia:

- Added.
- Removed.
- Changed.
- Unchanged.

Estrategia:
1. Comparar tokens o palabras.
2. Refinar las diferencias dentro de cada token mediante comparación de caracteres cuando sea necesario.
3. Generar múltiples segmentos por línea.
4. Renderizar cada segmento con su estilo correspondiente.

Requisitos:
- Detectar múltiples modificaciones separadas dentro de una línea.
- No resaltar texto que permanece idéntico.
- Soportar Unicode y límites válidos de caracteres.
- Evitar cálculos costosos en líneas excesivamente largas.
- Calcular diferencias intralínea solamente en filas modificadas.
- Mantener compatibilidad con resaltado sintáctico de `syntect`.
- Funcionar con word wrap activado y desactivado.
- No depender de un único intervalo de resaltado.

Crear un modelo reutilizable de segmentos, por ejemplo:

`DiffSpan { start, end, kind }`

Adaptar los tipos definitivos a las estructuras existentes.

## 5. Fase 3 — Mejorar las vistas

### 5.1. Side-by-side

Mantenerla como vista predeterminada.

Mejorar:
- Resaltado intralínea.
- Alineamiento visual.
- Word wrap.
- Diferencias múltiples por línea.
- Navegación entre cambios.
- Consistencia de selección y acciones de combinación.

No degradar el comportamiento actual.

### 5.2. Unified

Revisar `paint_unified()` en `src/diffview/paint.rs`.

Corregir el problema de las filas modificadas que actualmente dividen el espacio vertical entre las dos versiones, reduciendo demasiado la altura disponible para el texto.

Implementar una presentación Unified convencional:

- Líneas eliminadas con prefijo `-`.
- Líneas agregadas con prefijo `+`.
- Líneas sin cambios con prefijo de contexto.
- Altura completa por línea.
- Números de línea de ambos archivos.
- Resaltado intralínea.
- Word wrap.
- Scroll horizontal y vertical.
- Acciones de combinación compatibles cuando correspondan.

La vista Unified debe ser realmente utilizable, no solamente una representación visual simplificada.

### 5.3. Inline

Agregar una tercera modalidad de presentación:

- Una sola columna.
- Líneas eliminadas y agregadas consecutivamente.
- Prefijos `-` y `+`.
- Resaltado intralínea.
- Números de línea.
- Contexto plegable.
- Navegación entre diferencias.

Reutilizar el mismo resultado de comparación utilizado por Side-by-side y Unified.

No implementar un motor independiente para esta vista.

## 6. Fase 4 — Comparación estructural

Archivo de referencia: `src/structured_diff.rs`.

Actualmente la comparación semántica se basa principalmente en normalización textual. Ampliarla hacia una representación estructural real.

### 6.1. JSON, YAML, TOML y XML

Implementar una representación de nodos que permita identificar:

- Added.
- Removed.
- Changed.
- Unchanged.

Cada diferencia debe poder identificar su ubicación mediante una ruta o identificador estructural.

Ejemplos conceptuales:
- `$.usuario.nombre`
- `$.productos[2].precio`

Mostrar diferencias por nodo y permitir expandir o contraer estructuras.

Mantener disponible la comparación textual original.

La comparación estructural no debe ocultar diferencias que puedan ser importantes para el usuario. Por ejemplo, ofrecer una modalidad textual cuando el orden o formato original tenga relevancia.

No agregar soporte para un formato sin disponer de un parser adecuado.

### 6.2. CSV

Revisar `normalize_csv_pair()`.

La normalización actual alinea columnas y reconstruye texto, pero no ofrece una comparación real de registros y celdas.

Implementar una vista tabular:
- Identificación de columnas.
- Selección de una o varias columnas clave.
- Alineamiento de registros por clave.
- Detección de filas agregadas y eliminadas.
- Identificación de celdas modificadas.
- Tratamiento de claves duplicadas y registros sin clave.
- Conservación de los valores originales.
- Manejo correcto de delimitadores, comillas y campos vacíos.

Mantener también la posibilidad de comparar CSV como texto.

## 7. Fase 5 — Rendimiento y escalabilidad

Aplicar optimizaciones sin sacrificar precisión.

Requisitos:
- Mantener virtualización de filas.
- Mantener plegado de contexto.
- Reutilizar cachés existentes.
- Cachear resultados de comparación cuando sea seguro.
- Evitar recalcular resaltado sintáctico innecesariamente.
- Calcular diferencias intralínea bajo demanda.
- Limitar los algoritmos costosos.
- Implementar ejecución asíncrona para comparaciones grandes cuando resulte necesario.
- Permitir cancelar cálculos obsoletos.
- Evitar que una comparación bloquee la interfaz.
- Evitar copias completas de contenidos cuando puedan utilizarse referencias.

Definir umbrales para seleccionar estrategias de comparación según tamaño y complejidad.

No introducir concurrencia innecesaria en archivos pequeños.

## 8. Fase 6 — Pruebas

Ampliar `src/diffview/tests.rs` y crear pruebas específicas para los nuevos módulos.

Casos obligatorios:

### Motor
- Inserciones y eliminaciones simples.
- Modificaciones de líneas.
- Líneas similares consecutivas.
- Líneas repetidas.
- Bloques reordenados.
- Bloques movidos y modificados.
- Bloques grandes.
- Archivos vacíos.
- Archivos con una sola línea.

### Intralínea
- Una modificación.
- Varias modificaciones separadas.
- Inserciones y eliminaciones dentro de una línea.
- Texto Unicode.
- Líneas muy largas.
- Texto idéntico.

### Presentación
- Side-by-side.
- Unified.
- Inline.
- Word wrap.
- Context folding.
- Selección y navegación.
- Merge y edición.

### Estructural
- JSON con claves reordenadas.
- Valores modificados.
- Nodos agregados y eliminados.
- Arrays.
- Estructuras anidadas.
- CSV con columnas reordenadas.
- CSV con filas agregadas, eliminadas y modificadas.
- Claves duplicadas.

### Regresión
Verificar que las funcionalidades existentes sigan funcionando:
- Búsqueda.
- Selección.
- Edición.
- Undo/redo.
- Merge.
- Scroll.
- Resaltado sintáctico.
- Comparación binaria.
- Comparación de imágenes.

Agregar benchmarks para comparar los algoritmos y detectar regresiones de rendimiento.

## 9. Fase 7 — Organización del código

La organización final debe separar responsabilidades sin realizar una reescritura innecesaria.

Estructura conceptual de referencia:

`src/diffview/`
- `engine/`: algoritmos y alineamiento.
- `model/`: resultados, filas, hunks y segmentos.
- `presentation/`: Side-by-side, Unified e Inline.
- `tests/`: pruebas específicas.

No es obligatorio crear exactamente esta estructura. Primero evaluar si los módulos actuales permiten incorporar las mejoras con menos cambios.

El principio fundamental es separar:

1. Cálculo de diferencias.
2. Modelo de resultados.
3. Presentación visual.
4. Operaciones de edición y combinación.

Las tres vistas deben consumir el mismo modelo de resultados.

## 10. Orden de implementación

Implementar en este orden:

1. Corregir el toggle Detect Moved.
2. Mejorar alineamiento de líneas.
3. Implementar múltiples segmentos intralínea.
4. Mejorar Side-by-side.
5. Corregir Unified.
6. Implementar Inline.
7. Ampliar detección de movimientos.
8. Implementar comparación estructural.
9. Implementar comparación tabular CSV.
10. Optimizar rendimiento.
11. Completar pruebas y benchmarks.

Cada etapa debe compilar y mantener las funcionalidades anteriores.

## 11. Criterios de aceptación

El trabajo estará terminado cuando:

- Las líneas modificadas se alineen correctamente en casos complejos.
- No se emparejen líneas sin relación solamente por su posición.
- El resaltado intralínea identifique múltiples segmentos.
- El resaltado funcione con word wrap.
- Detect Moved actualice correctamente el resultado.
- Unified sea legible y funcional.
- Inline esté disponible y utilice el mismo modelo de comparación.
- Los formatos estructurados puedan mostrar diferencias por nodo.
- CSV pueda comparar registros y celdas.
- Las comparaciones grandes no bloqueen la interfaz.
- Las funcionalidades existentes continúen operativas.
- Las pruebas y compilación finalicen correctamente.

## 12. Entregables

Al terminar, entregar:

1. Código implementado.
2. Listado de archivos creados, modificados y eliminados.
3. Resumen de cambios por fase.
4. Dependencias nuevas, si las hubiera, y su justificación.
5. Resultados de pruebas.
6. Resultados de compilación.
7. Benchmarks relevantes.
8. Limitaciones conocidas.
9. Funcionalidades pendientes, si las hubiera.

No declarar una fase terminada si solamente está parcialmente implementada.
