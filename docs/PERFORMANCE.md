# Rendimiento reproducible

Las mediciones se ejecutan solo bajo demanda (`#[ignore]`) para que `cargo test`
siga siendo rápido y no dependa de equipos concretos. Usa siempre
`--release` y anota CPU, disco y sistema operativo junto a los resultados.

## Comparador de archivos

```bash
MIRROR_FILE_BENCH_FILES=100000 MIRROR_FILE_BENCH_MB=64 \
cargo test --release --locked -- --ignored --nocapture file_perf
```

- `MIRROR_FILE_BENCH_FILES`: número de archivos por lado (árbol sintético,
  un 10 % modificado).
- `MIRROR_FILE_BENCH_MB`: tamaño de cada archivo grande; el lado derecho
  cambia bytes al final para forzar comparación de contenido.
- Salida: tiempo de preparación, comparación, diferencias y RSS pico del
  proceso en Linux.

## Database Compare

```bash
MIRROR_BENCH_ROWS=1000000 \
cargo test --release --locked --offline --lib medicion_de_almacen_y_script \
  -- --ignored --nocapture
```

- `MIRROR_BENCH_ROWS`: filas por lado (10k, 100k, 250k, 1M...).
- `MIRROR_BENCH_EXACT=1`: fuerza tablas sin clave y modo exacto de
  multiconjunto.
- La salida incluye tiempo de diff + inserción en el almacén temporal,
  apertura de página, tamaño del almacén, tiempo/tamaño del script y RSS pico.

Referencia local (Linux x86_64, release, SQLite en el mismo proceso que las
bases de prueba):

| Filas | Diferencias | Diff + inserción | Página | Almacén | Script | RSS pico |
|---:|---:|---:|---:|---:|---:|---:|
| 10 000 | 10 000 | 86 ms | 2,3 ms | 1,8 MB | 64 ms / 0,7 MB | 29,9 MB |
| 100 000 | 100 000 | 1,24 s | 2,5 ms | 18,5 MB | 0,64 s / 7,0 MB | 82,4 MB |
| 250 000 | 250 000 | 2,33 s | 2,4 ms | 46,6 MB | 1,20 s / 17,8 MB | 85,3 MB |
| 1 000 000 | 1 000 000 | 10,5 s | 2,5 ms | 187 MB | 4,8 s / 71,8 MB | 78,4 MB |

Modo exacto sin clave:

| Filas | Diferencias | Diff + almacén | Página | Almacén | RSS pico |
|---:|---:|---:|---:|---:|---:|
| 100 000 | 200 000 | 6,8 s | 2,1 ms | 18,6 MB | 79,0 MB |
| 250 000 | 500 000 | 19,7 s | 2,1 ms | 47,1 MB | 86,8 MB |
| 1 000 000 | 2 000 000 | 74,0 s | 1,6 ms | 189,8 MB | 86,6 MB |

El RSS incluye las dos bases SQLite de prueba abiertas en el mismo proceso;
en la aplicación real los datos viven en servidores remotos.

## Respuesta de la interfaz

La UI no se mide automáticamente porque depende del backend gráfico. Para
revisarla manualmente:

1. Abrir una comparación de 100k+ diferencias.
2. Desplazarse por la grilla y cambiar filtros.
3. Comprobar que la ventana sigue respondiendo mientras se compara o genera
   el script.
4. Medir RAM con `ps`/Monitor del sistema durante la comparación, la apertura
   de páginas y la exportación de informes.

## Pruebas SQL reales

Las pruebas de integración se omiten si no existen las variables:

```bash
MIRROR_TEST_PG_URL=postgres://postgres:postgres@127.0.0.1:5432/postgres \
MIRROR_TEST_MYSQL_URL='mysql://root:root@127.0.0.1:3306/mirror_mm_test?ssl-mode=disabled' \
MIRROR_TEST_MARIADB_URL='mysql://root:root@127.0.0.1:3307/mirror_mm_test?ssl-mode=disabled' \
cargo test --locked --test db_integration -- --nocapture
```

El job `sql-integration` del workflow CI levanta PostgreSQL 16, MySQL 8 y
MariaDB 10.11 como servicios y ejecuta estas pruebas.
