//! Detección de bloques movidos, separada del cálculo principal del diff para
//! poder recalcularla de forma independiente (p. ej. al activar/desactivar el
//! toggle «Detect Moved») sin volver a comparar los archivos.
//!
//! Etapas:
//! 1. Coincidencia exacta de bloques de 3+ líneas no vacías (única en ambos lados).
//! 2. Bloques pequeños (1-2 líneas) con contenido sustancial y posición distinta.
//! 3. Bloques movidos con pequeñas modificaciones (similitud alta, no exacta):
//!    se marcan como ambiguos (`moved_fuzzy`) y no se tratan como seguros.

use super::align::line_similarity;
use super::{Kind, Row};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;

/// Máximo de bloques candidatos por lado (control de tiempo).
const MAX_BLOCKS: usize = 4096;
/// Similitud media mínima para considerar un bloque movido con modificaciones.
const FUZZY_SIMILARITY: f32 = 0.85;
/// Longitud mínima (trimmed) de una línea para mover bloques de 1-2 líneas.
const SMALL_LINE_MIN: usize = 8;

/// Par de rangos de filas del modelo que forman un mismo bloque movido:
/// `left` es la copia eliminada del panel izquierdo y `right` la insertada en
/// el derecho. Se usa para dibujar una única cinta entre ambos bloques, aunque
/// solo una parte de cada uno esté visible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MovedPair {
    pub left: Range<usize>,
    pub right: Range<usize>,
}

struct MovedBlock {
    start: usize,
    end: usize,
    start_line: usize,
    hash: u64,
    lines: Vec<String>,
    non_empty: usize,
    matched: bool,
}

impl MovedBlock {
    fn same_as(&self, other: &Self) -> bool {
        self.hash == other.hash
            && self.end - self.start == other.end - other.start
            && self.lines == other.lines
    }

    /// Contenido sustancial: evita falsos positivos con líneas repetidas
    /// cortas o de pura puntuación («}», «return;», …).
    fn substantial(&self) -> bool {
        self.lines.iter().all(|l| {
            let t = l.trim();
            t.is_empty()
                || (t.chars().count() >= SMALL_LINE_MIN && t.chars().any(|c| c.is_alphanumeric()))
        })
    }
}

/// Borra las marcas de movimiento (para recalcular la detección desde cero).
pub(super) fn clear_moved(rows: &mut [Row]) {
    for r in rows.iter_mut() {
        r.is_moved = false;
        r.moved_peer_line = None;
        r.moved_fuzzy = false;
    }
}

/// Reconstruye los pares de bloques movidos a partir de las marcas ya puestas
/// en las filas. Cada bloque es un tramo contiguo puro (solo izquierda o solo
/// derecha); la clave `(línea_izq_inicial, línea_der_inicial)` lo empareja con
/// su copia opuesta sin ambigüedad.
pub(super) fn collect_moved_pairs(rows: &[Row]) -> Vec<MovedPair> {
    let mut destinations: HashMap<(usize, usize), Range<usize>> = HashMap::new();
    let mut i = 0usize;
    while i < rows.len() {
        let r = &rows[i];
        if !r.is_moved || r.moved_peer_line.is_none() || r.l.is_some() == r.r.is_some() {
            i += 1;
            continue;
        }
        let side_left = r.l.is_some();
        let start = i;
        while i < rows.len() {
            let n = &rows[i];
            let same_side = n.l.is_some() == side_left && n.r.is_some() != side_left;
            if !n.is_moved
                || n.moved_peer_line.is_none()
                || !same_side
                || n.l.is_some() == n.r.is_some()
            {
                break;
            }
            i += 1;
        }
        let end = i;
        let first = &rows[start];
        if side_left {
            // Se emparejará en la pasada siguiente usando las claves de destino.
            continue;
        }
        let key = (first.moved_peer_line.unwrap(), first.r.unwrap());
        destinations.insert(key, start..end);
    }

    let mut pairs = Vec::new();
    i = 0;
    while i < rows.len() {
        let r = &rows[i];
        if !r.is_moved || r.moved_peer_line.is_none() || r.l.is_none() || r.r.is_some() {
            i += 1;
            continue;
        }
        let start = i;
        while i < rows.len() {
            let n = &rows[i];
            if !n.is_moved || n.moved_peer_line.is_none() || n.l.is_none() || n.r.is_some() {
                break;
            }
            i += 1;
        }
        let first = &rows[start];
        let key = (first.l.unwrap(), first.moved_peer_line.unwrap());
        if let Some(right) = destinations.get(&key) {
            pairs.push(MovedPair {
                left: start..i,
                right: right.clone(),
            });
        }
    }
    pairs
}

/// Detecta bloques contiguos eliminados en un punto y vuelto a insertar en otro,
/// y anota sus filas con `is_moved` y la referencia cruzada entre origen/destino.
pub(super) fn detect_moved_blocks(rows: &mut [Row], lines_l: &[String], lines_r: &[String]) {
    let mut deleted: Vec<MovedBlock> = Vec::new();
    let mut inserted: Vec<MovedBlock> = Vec::new();
    let mut i = 0usize;
    while i < rows.len() {
        let kind = rows[i].kind;
        if kind != Kind::Removed && kind != Kind::Added {
            i += 1;
            continue;
        }
        let start = i;
        while i < rows.len() && rows[i].kind == kind {
            i += 1;
        }
        let end = i;
        let mut hasher = DefaultHasher::new();
        let mut normalized = Vec::with_capacity(end - start);
        let mut non_empty = 0usize;
        for r in &rows[start..end] {
            let text = if kind == Kind::Removed {
                r.l.and_then(|l| lines_l.get(l.saturating_sub(1)))
            } else {
                r.r.and_then(|l| lines_r.get(l.saturating_sub(1)))
            };
            let text = text.map(|s| s.trim()).unwrap_or("");
            if !text.is_empty() {
                non_empty += 1;
            }
            text.hash(&mut hasher);
            normalized.push(text.to_string());
        }
        if non_empty == 0 {
            continue;
        }
        let start_line = if kind == Kind::Removed {
            rows[start].l.unwrap_or(1)
        } else {
            rows[start].r.unwrap_or(1)
        };
        let block = MovedBlock {
            start,
            end,
            start_line,
            hash: hasher.finish(),
            lines: normalized,
            non_empty,
            matched: false,
        };
        if kind == Kind::Removed {
            if deleted.len() < MAX_BLOCKS {
                deleted.push(block);
            }
        } else if inserted.len() < MAX_BLOCKS {
            inserted.push(block);
        }
    }

    // Etapa 1: bloques exactos de 3+ líneas no vacías, únicos en ambos lados.
    for di in 0..deleted.len() {
        if deleted[di].matched || deleted[di].non_empty < 3 {
            continue;
        }
        if deleted.iter().filter(|b| b.same_as(&deleted[di])).count() != 1 {
            continue;
        }
        let mut matches = inserted
            .iter()
            .enumerate()
            .filter(|(_, b)| !b.matched && b.same_as(&deleted[di]));
        let Some((ti, _)) = matches.next() else {
            continue;
        };
        if matches.next().is_some() {
            continue;
        }
        mark_pair(rows, &deleted[di], &inserted[ti], false);
        deleted[di].matched = true;
        inserted[ti].matched = true;
    }

    // Etapa 2: bloques pequeños (1-2 líneas) con contenido sustancial, únicos y
    // en posición distinta (si no, sería un reemplazo, no un movimiento).
    for di in 0..deleted.len() {
        if deleted[di].matched
            || deleted[di].non_empty == 0
            || deleted[di].non_empty > 2
            || !deleted[di].substantial()
        {
            continue;
        }
        if deleted.iter().filter(|b| b.same_as(&deleted[di])).count() != 1 {
            continue;
        }
        let mut matches = inserted.iter().enumerate().filter(|(_, b)| {
            !b.matched && b.same_as(&deleted[di]) && b.start_line != deleted[di].start_line
        });
        let Some((ti, _)) = matches.next() else {
            continue;
        };
        if matches.next().is_some() {
            continue;
        }
        mark_pair(rows, &deleted[di], &inserted[ti], false);
        deleted[di].matched = true;
        inserted[ti].matched = true;
    }

    // Etapa 3: bloques movidos con pequeñas modificaciones (ambiguos), sin
    // límite de longitud. Los candidatos se agrupan por número de líneas y la
    // similitud se corta en cuanto ya no puede alcanzar el umbral, para que los
    // bloques largos no penalicen el cálculo.
    let pending_d: Vec<usize> = (0..deleted.len())
        .filter(|&i| !deleted[i].matched && deleted[i].non_empty >= 2)
        .collect();
    let mut inserted_by_len: HashMap<usize, Vec<usize>> = HashMap::new();
    for (ti, b) in inserted.iter().enumerate() {
        if !b.matched && b.non_empty >= 2 {
            inserted_by_len.entry(b.lines.len()).or_default().push(ti);
        }
    }
    for di in pending_d {
        if deleted[di].matched {
            continue;
        }
        let Some(candidates) = inserted_by_len.get(&deleted[di].lines.len()) else {
            continue;
        };
        let mut best: Option<(usize, f32)> = None;
        let mut ties = 0usize;
        for &ti in candidates {
            if inserted[ti].matched {
                continue;
            }
            let Some(sim) =
                block_similarity(&deleted[di].lines, &inserted[ti].lines, FUZZY_SIMILARITY)
            else {
                continue;
            };
            ties += 1;
            if best.is_none_or(|(_, s)| sim > s) {
                best = Some((ti, sim));
            }
        }
        // Movimiento ambiguo: solo si hay un único candidato claro.
        if ties == 1 {
            if let Some((ti, _)) = best {
                mark_pair(rows, &deleted[di], &inserted[ti], true);
                deleted[di].matched = true;
                inserted[ti].matched = true;
            }
        }
    }
}

/// Similitud media línea a línea entre dos bloques de la misma longitud.
/// Devuelve `None` en cuanto la media ya no puede alcanzar `min_similarity`.
fn block_similarity(a: &[String], b: &[String], min_similarity: f32) -> Option<f32> {
    if a.len() != b.len() || a.is_empty() {
        return None;
    }
    let scored = a
        .iter()
        .zip(b)
        .filter(|(x, y)| !(x.is_empty() && y.is_empty()))
        .count();
    if scored == 0 {
        return None;
    }
    let mut acc = 0f32;
    let mut remaining = scored;
    for (x, y) in a.iter().zip(b) {
        if x.is_empty() && y.is_empty() {
            continue;
        }
        remaining -= 1;
        acc += line_similarity(x, y, false);
        // Aunque todas las líneas restantes fueran idénticas, no se llegaría
        // al umbral: se descarta el par sin seguir comparando el resto.
        if (acc + remaining as f32) / (scored as f32) < min_similarity {
            return None;
        }
    }
    let avg = acc / scored as f32;
    (avg >= min_similarity).then_some(avg)
}

fn mark_pair(rows: &mut [Row], d: &MovedBlock, t: &MovedBlock, fuzzy: bool) {
    // Cada fila apunta a su línea homóloga del bloque opuesto (no todas a la
    // primera), para que los conectores de bloques multilínea abarquen todo
    // el alto real en ambos lados.
    for (k, row) in rows[d.start..d.end].iter_mut().enumerate() {
        row.is_moved = true;
        row.moved_peer_line = Some(t.start_line + k);
        row.moved_fuzzy = fuzzy;
    }
    for (k, row) in rows[t.start..t.end].iter_mut().enumerate() {
        row.is_moved = true;
        row.moved_peer_line = Some(d.start_line + k);
        row.moved_fuzzy = fuzzy;
    }
}

#[cfg(test)]
mod tests {
    use crate::diffview::DiffView;

    fn rows_of(a: &str, b: &str) -> DiffView {
        DiffView::from_texts(a, b, true, true, true)
    }

    #[test]
    fn bloque_exacto_de_tres_lineas() {
        // Dos bloques del mismo tamaño: el diff representa uno como eliminado
        // y el otro como insertado; la detección debe emparejarlos.
        let a = "alpha\nbeta\ngamma\nuno\ndos\ntres\n";
        let b = "uno\ndos\ntres\nalpha\nbeta\ngamma\n";
        let d = rows_of(a, b);
        assert!(d.moved_block_count() >= 1);
        assert!(d.rows.iter().any(|r| r.is_moved && !r.moved_fuzzy));
        assert_eq!(d.moved_pairs.len(), 1, "un bloque movido forma un solo par");
        let pair = &d.moved_pairs[0];
        assert_eq!(pair.left.len(), 3);
        assert_eq!(pair.right.len(), 3);
        assert!(pair.left.end <= pair.right.start);
    }

    #[test]
    fn bloque_pequeno_sustancial_se_detecta() {
        let a = "inicio\nvalor_importante = 42\nmedio\nfin\n";
        let b = "inicio\nmedio\nfin\nvalor_importante = 42\n";
        let d = rows_of(a, b);
        assert!(
            d.rows.iter().any(|r| r.is_moved),
            "una línea sustancial movida debe detectarse"
        );
    }

    #[test]
    fn lineas_repetidas_no_generan_falsos_positivos() {
        let a = "}\n}\n}\n";
        let b = "}\n}\n}\n}\n";
        let d = rows_of(a, b);
        assert!(
            !d.rows.iter().any(|r| r.is_moved),
            "líneas repetidas y triviales no deben marcarse como movidas"
        );
    }

    #[test]
    fn bloque_movido_con_modificacion_se_marca_ambiguo() {
        // Todas las líneas del bloque cambian un poco: el diff las separa en
        // un tramo eliminado y otro insertado, y la etapa difusa los empareja.
        let a = "inicio\nalpha uno\nalpha dos\nalpha tres\nmedio\nfin\n";
        let b = "inicio\nmedio\nfin\nalpha uno!\nalpha dos!\nalpha tres!\n";
        let d = rows_of(a, b);
        assert!(
            d.rows.iter().any(|r| r.is_moved && r.moved_fuzzy),
            "un bloque movido con una pequeña modificación debe marcarse como ambiguo"
        );
    }

    #[test]
    fn bloque_movido_difuso_largo_conserva_todos_los_desplazamientos() {
        let n = 72usize;
        let mut a = String::from("inicio\n");
        for i in 0..n {
            a.push_str(&format!("linea_movida_{i:03} = valor_{i:03}\n"));
        }
        a.push_str("medio\nfin\n");
        let mut b = String::from("inicio\nmedio\nfin\n");
        for i in 0..n {
            b.push_str(&format!("linea_movida_{i:03} = valor_{i:03}!\n"));
        }
        let d = rows_of(&a, &b);
        let mut src = Vec::new();
        let mut dst = Vec::new();
        for r in &d.rows {
            if !(r.is_moved && r.moved_fuzzy) {
                continue;
            }
            let peer = r.moved_peer_line.expect("referencia cruzada");
            if r.l.is_some() && r.r.is_none() {
                src.push(peer);
            } else if r.r.is_some() && r.l.is_none() {
                dst.push(peer);
            }
        }
        assert_eq!(src.len(), n, "deben marcarse las {n} líneas de origen");
        assert_eq!(dst.len(), n, "deben marcarse las {n} líneas de destino");
        for k in 1..n {
            assert_eq!(src[k], src[0] + k, "origen → destino por desplazamiento");
            assert_eq!(dst[k], dst[0] + k, "destino → origen por desplazamiento");
        }
    }

    #[test]
    fn toggle_recalcula_sin_recomparar() {
        let a = "alpha\nbeta\ngamma\nuno\ndos\ntres\n";
        let b = "uno\ndos\ntres\nalpha\nbeta\ngamma\n";
        let mut d = rows_of(a, b);
        assert!(d.rows.iter().any(|r| r.is_moved));
        assert_eq!(d.moved_pairs.len(), 1);
        d.detect_moved = false;
        d.refresh_moved();
        assert!(!d.rows.iter().any(|r| r.is_moved));
        assert!(d.moved_pairs.is_empty());
        d.detect_moved = true;
        d.refresh_moved();
        assert!(d.rows.iter().any(|r| r.is_moved));
        assert_eq!(d.moved_pairs.len(), 1);
        // Las filas no cambian de orden ni de cantidad al alternar la detección.
        let kinds: Vec<_> = d.rows.iter().map(|r| r.kind).collect();
        d.detect_moved = false;
        d.refresh_moved();
        assert_eq!(kinds, d.rows.iter().map(|r| r.kind).collect::<Vec<_>>());
    }
}
