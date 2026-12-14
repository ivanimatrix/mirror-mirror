//! Comparación tabular real de CSV/TSV: registros alineados por columnas clave
//! y detección de celdas modificadas, con tratamiento de claves duplicadas y
//! registros sin clave. La comparación como texto sigue disponible.

use crate::structured_diff::{detect_delimiter, parse_delimited};
use std::collections::HashMap;

/// Máximo de registros por lado para la vista tabular (si no, texto).
pub const MAX_ROWS: usize = 50_000;

/// Tabla CSV parseada: encabezado + registros con los valores originales.
#[derive(Clone, Debug)]
pub struct CsvTable {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl CsvTable {
    pub fn parse(text: &str, delimiter: u8) -> Self {
        let mut rows = parse_delimited(text, delimiter as char);
        let header = if rows.is_empty() {
            Vec::new()
        } else {
            rows.remove(0)
        };
        Self { header, rows }
    }
}

/// Estado de una celda alineada.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    Same,
    Changed,
    /// La columna solo existe en el lado izquierdo.
    Removed,
    /// La columna solo existe en el lado derecho.
    Added,
}

/// Estado de un registro.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Same,
    Added,
    Removed,
    Changed,
}

/// Registro alineado de la comparación tabular.
#[derive(Clone, Debug)]
pub struct CsvRowDiff {
    pub kind: RowKind,
    /// Valores alineados al esquema de columnas (huecos como cadena vacía).
    pub left: Option<Vec<String>>,
    pub right: Option<Vec<String>>,
    pub cells: Vec<CellKind>,
    /// Clave visible del registro.
    pub key: String,
    /// La clave está duplicada en su lado (el emparejamiento usó la ocurrencia).
    pub dup: bool,
}

/// Resultado de la comparación tabular.
#[derive(Clone, Debug)]
pub struct CsvDiff {
    /// Esquema de columnas: encabezado izquierdo + columnas extra del derecho.
    pub columns: Vec<String>,
    /// Índices (en `columns`) de las columnas clave elegidas.
    pub key_cols: Vec<usize>,
    pub rows: Vec<CsvRowDiff>,
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
}

/// Detecta el delimitador de cada lado y parsea las dos tablas.
pub fn parse_pair(
    left: &str,
    right: &str,
    left_delimiter: u8,
    right_delimiter: u8,
) -> (CsvTable, CsvTable) {
    let dl = detect_delimiter(left, left_delimiter);
    let dr = detect_delimiter(right, right_delimiter);
    (CsvTable::parse(left, dl), CsvTable::parse(right, dr))
}

/// Elige una clave por defecto: la primera columna llamada «id» (sin distinguir
/// mayúsculas) o, si no hay, la primera columna.
pub fn default_keys(columns: &[String]) -> Vec<usize> {
    if columns.is_empty() {
        return vec![];
    }
    for (i, c) in columns.iter().enumerate() {
        if c.eq_ignore_ascii_case("id") || c.eq_ignore_ascii_case("key") {
            return vec![i];
        }
    }
    vec![0]
}

/// Alinea una fila al esquema de columnas por nombre de encabezado.
fn align_row(header: &[String], row: &[String], columns: &[String]) -> Vec<String> {
    let index: HashMap<&str, usize> = header
        .iter()
        .enumerate()
        .map(|(i, name)| (name.as_str(), i))
        .collect();
    columns
        .iter()
        .map(|name| {
            index
                .get(name.as_str())
                .and_then(|&i| row.get(i))
                .cloned()
                .unwrap_or_default()
        })
        .collect()
}

fn key_of(row: &[String], key_cols: &[usize]) -> String {
    key_cols
        .iter()
        .map(|&i| row.get(i).map(String::as_str).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\u{1f}")
}

/// Compara las dos tablas alineando los registros por las columnas clave.
/// Claves duplicadas: se emparejan por orden de ocurrencia. Registros sin
/// clave (todas las celdas clave vacías): se alinean por posición entre sí.
pub fn diff_tables(left: &CsvTable, right: &CsvTable, key_cols: &[usize]) -> CsvDiff {
    let mut columns = left.header.clone();
    for name in &right.header {
        if !columns.iter().any(|c| c == name) {
            columns.push(name.clone());
        }
    }
    let lrows: Vec<Vec<String>> = left
        .rows
        .iter()
        .map(|r| align_row(&left.header, r, &columns))
        .collect();
    let rrows: Vec<Vec<String>> = right
        .rows
        .iter()
        .map(|r| align_row(&right.header, r, &columns))
        .collect();

    // Índice de claves por ocurrencia; los registros sin clave van aparte.
    let mut index: HashMap<String, Vec<usize>> = HashMap::new();
    let mut keyless: Vec<usize> = Vec::new();
    let mut dup_keys: HashMap<String, usize> = HashMap::new();
    for (i, row) in rrows.iter().enumerate() {
        let k = key_of(row, key_cols);
        if k.trim_matches('\u{1f}').is_empty() {
            keyless.push(i);
        } else {
            *dup_keys.entry(k.clone()).or_insert(0) += 1;
            index.entry(k).or_default().push(i);
        }
    }
    let mut used = vec![false; rrows.len()];
    let mut occurrence: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<CsvRowDiff> = Vec::new();
    let mut keyless_pos = 0usize;
    let (mut added, mut removed, mut changed) = (0usize, 0usize, 0usize);

    // Presencia real de cada columna en cada encabezado: una columna que solo
    // existe en un lado no es un «valor modificado», es agregada/eliminada.
    let l_has: Vec<bool> = columns.iter().map(|c| left.header.contains(c)).collect();
    let r_has: Vec<bool> = columns.iter().map(|c| right.header.contains(c)).collect();
    let cell_kinds = |l: Option<&Vec<String>>, r: Option<&Vec<String>>| -> Vec<CellKind> {
        columns
            .iter()
            .enumerate()
            .map(|(i, _)| {
                let lv = l.and_then(|v| v.get(i));
                let rv = r.and_then(|v| v.get(i));
                match (lv, rv) {
                    (Some(x), Some(y)) => {
                        if !l_has[i] {
                            CellKind::Added
                        } else if !r_has[i] {
                            CellKind::Removed
                        } else if x == y {
                            CellKind::Same
                        } else {
                            CellKind::Changed
                        }
                    }
                    (Some(_), None) => CellKind::Removed,
                    (None, Some(_)) => CellKind::Added,
                    (None, None) => CellKind::Same,
                }
            })
            .collect()
    };

    for lrow in &lrows {
        let k = key_of(lrow, key_cols);
        let matched: Option<usize> = if k.trim_matches('\u{1f}').is_empty() {
            let m = keyless.get(keyless_pos).copied();
            if m.is_some() {
                keyless_pos += 1;
            }
            m
        } else {
            let occ = occurrence.entry(k.clone()).or_insert(0);
            let m = index.get(&k).and_then(|v| v.get(*occ)).copied();
            if m.is_some() {
                *occ += 1;
            }
            m
        };
        if let Some(ri) = matched {
            used[ri] = true;
            let rrow = &rrows[ri];
            let cells = cell_kinds(Some(lrow), Some(rrow));
            let is_changed = cells.iter().any(|c| *c != CellKind::Same);
            let kind = if is_changed {
                RowKind::Changed
            } else {
                RowKind::Same
            };
            if is_changed {
                changed += 1;
            }
            out.push(CsvRowDiff {
                kind,
                left: Some(lrow.clone()),
                right: Some(rrow.clone()),
                cells,
                key: k.replace('\u{1f}', " · "),
                dup: dup_keys.get(&k).copied().unwrap_or(0) > 1,
            });
        } else {
            removed += 1;
            out.push(CsvRowDiff {
                kind: RowKind::Removed,
                left: Some(lrow.clone()),
                right: None,
                cells: cell_kinds(Some(lrow), None),
                key: k.replace('\u{1f}', " · "),
                dup: false,
            });
        }
    }
    for (i, rrow) in rrows.iter().enumerate() {
        if used[i] {
            continue;
        }
        added += 1;
        out.push(CsvRowDiff {
            kind: RowKind::Added,
            left: None,
            right: Some(rrow.clone()),
            cells: cell_kinds(None, Some(rrow)),
            key: key_of(rrow, key_cols).replace('\u{1f}', " · "),
            dup: false,
        });
    }
    CsvDiff {
        columns,
        key_cols: key_cols.to_vec(),
        rows: out,
        added,
        removed,
        changed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables(a: &str, b: &str) -> (CsvTable, CsvTable) {
        parse_pair(a, b, b',', b',')
    }

    #[test]
    fn columnas_reordenadas_sin_cambios() {
        let (l, r) = tables("id,nombre\n1,Ana\n2,Luis\n", "nombre,id\nAna,1\nLuis,2\n");
        let d = diff_tables(&l, &r, &[0]);
        assert_eq!((d.added, d.removed, d.changed), (0, 0, 0));
        assert_eq!(d.columns, vec!["id", "nombre"]);
    }

    #[test]
    fn filas_agregadas_eliminadas_y_celdas_modificadas() {
        let (l, r) = tables(
            "id,nombre,edad\n1,Ana,30\n2,Luis,25\n3,Eva,40\n",
            "id,nombre,edad\n1,Ana,31\n3,Eva,40\n4,Ivan,50\n",
        );
        let d = diff_tables(&l, &r, &[0]);
        assert_eq!((d.added, d.removed, d.changed), (1, 1, 1));
        let changed = d.rows.iter().find(|x| x.kind == RowKind::Changed).unwrap();
        assert_eq!(changed.key, "1");
        assert_eq!(changed.cells[2], CellKind::Changed);
        assert_eq!(changed.cells[1], CellKind::Same);
        assert!(d
            .rows
            .iter()
            .any(|x| x.kind == RowKind::Added && x.key == "4"));
        assert!(d
            .rows
            .iter()
            .any(|x| x.kind == RowKind::Removed && x.key == "2"));
    }

    #[test]
    fn claves_duplicadas_se_emparejan_por_ocurrencia() {
        let (l, r) = tables("k,v\na,1\na,2\n", "k,v\na,1\na,9\n");
        let d = diff_tables(&l, &r, &[0]);
        assert_eq!((d.added, d.removed, d.changed), (0, 0, 1));
        assert!(d.rows.iter().any(|x| x.dup));
    }

    #[test]
    fn registros_sin_clave_se_alinean_por_posicion() {
        let (l, r) = tables("id,v\n,x\n,y\n", "id,v\n,x\n,z\n");
        let d = diff_tables(&l, &r, &[0]);
        assert_eq!((d.added, d.removed, d.changed), (0, 0, 1));
    }

    #[test]
    fn clave_multiple() {
        let (l, r) = tables("a,b,v\n1,2,x\n1,3,y\n", "a,b,v\n1,2,x\n1,3,z\n");
        let d = diff_tables(&l, &r, &[0, 1]);
        assert_eq!((d.added, d.removed, d.changed), (0, 0, 1));
        let ch = d.rows.iter().find(|x| x.kind == RowKind::Changed).unwrap();
        assert_eq!(ch.key, "1 · 3");
    }

    #[test]
    fn comillas_delimitadores_y_campos_vacios() {
        let (l, r) = tables(
            "id;txt;v\n1;\"hola; mundo\";\"con \"\"comillas\"\"\"\n2;;\n",
            "id;txt;v\n1;\"hola; mundo\";\"con \"\"comillas\"\"\"\n2;;\n",
        );
        assert_eq!(l.header, vec!["id", "txt", "v"]);
        assert_eq!(l.rows[0][1], "hola; mundo");
        assert_eq!(l.rows[0][2], "con \"comillas\"");
        assert_eq!(l.rows[1][1], "");
        let d = diff_tables(&l, &r, &[0]);
        assert_eq!((d.added, d.removed, d.changed), (0, 0, 0));
    }

    #[test]
    fn columnas_extra_de_un_lado() {
        let (l, r) = tables("id,a\n1,x\n", "id,a,b\n1,x,y\n");
        let d = diff_tables(&l, &r, &[0]);
        assert_eq!(d.columns, vec!["id", "a", "b"]);
        assert_eq!(d.changed, 1);
        let ch = &d.rows[0];
        assert_eq!(ch.cells[2], CellKind::Added);
    }

    #[test]
    fn valores_originales_se_conservan() {
        let (l, r) = tables("id,v\n1,  espacios  \n", "id,v\n1,  espacios  \n");
        let d = diff_tables(&l, &r, &[0]);
        assert_eq!(d.rows[0].left.as_ref().unwrap()[1], "  espacios  ");
    }
}
