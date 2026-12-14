//! Alineamiento de bloques modificados.
//!
//! Dentro de cada bloque reemplazado las líneas se emparejan por su relación
//! real (similitud de caracteres y de tokens), no por posición: el alineamiento
//! es global (programación dinámica con costes diferenciados) y las líneas sin
//! relación quedan como eliminadas/agregadas independientes. Los bloques grandes
//! se dividen por anclajes de líneas idénticas y, si aun así son enormes, usan
//! una heurística acotada con el mismo umbral de similitud.

use super::engine::row;
use super::{Kind, Row};
use std::collections::HashMap;

/// Umbral de similitud para alinear dos líneas como fila modificada.
pub(super) const MODIFIED_SIMILARITY: f32 = 0.55;
/// Coste de insertar o eliminar una línea en el alineamiento global.
const GAP_COST: f32 = 0.30;
/// Máximo de celdas de la matriz de alineamiento (control de memoria/tiempo).
const MAX_DP_CELLS: usize = 250_000;
/// Por encima de este producto se usa similitud barata (sin Levenshtein completo).
const CHEAP_SIM_CELLS: usize = 40_000;
/// Líneas más largas que esto usan similitud aproximada.
const LONG_LINE_CHARS: usize = 512;
/// Ventana de búsqueda de la heurística para bloques enormes.
const LOOKAHEAD: usize = 8;

/// Similitud normalizada por caracteres (1 - distancia de Levenshtein / longitud
/// máxima), con aproximación barata para líneas enormes.
fn char_similarity(a: &[char], b: &[char]) -> f32 {
    let (n, m) = (a.len(), b.len());
    let max = n.max(m);
    if max == 0 {
        return 1.0;
    }
    if a == b {
        return 1.0;
    }
    // Si la diferencia de longitudes ya descarta el umbral, no hace falta calcular la distancia.
    if n.abs_diff(m) as f32 / max as f32 > 1.0 - MODIFIED_SIMILARITY {
        return 0.0;
    }
    if n.saturating_mul(m) > 1_000_000 || max > LONG_LINE_CHARS * 4 {
        return prefix_suffix_similarity(a, b);
    }
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut cur = vec![0usize; m + 1];
    for i in 1..=n {
        cur[0] = i;
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    1.0 - prev[m] as f32 / max as f32
}

/// Aproximación barata: prefijo y sufijo comunes.
fn prefix_suffix_similarity(a: &[char], b: &[char]) -> f32 {
    let (n, m) = (a.len(), b.len());
    if n == 0 && m == 0 {
        return 1.0;
    }
    let mut prefix = 0;
    while prefix < n.min(m) && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < n.min(m) - prefix && a[n - 1 - suffix] == b[m - 1 - suffix] {
        suffix += 1;
    }
    ((prefix + suffix) as f32 * 2.0) / (n + m) as f32
}

/// Similitud de tokens (coeficiente de Dice sobre palabras): complementa a la
/// de caracteres cuando las palabras se reordenan o cambian de longitud.
fn token_similarity(a: &str, b: &str) -> f32 {
    fn tokens(s: &str) -> Vec<&str> {
        s.split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|t| !t.is_empty())
            .take(256)
            .collect()
    }
    let ta = tokens(a);
    let tb = tokens(b);
    if ta.is_empty() && tb.is_empty() {
        return 1.0;
    }
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    let mut counts: HashMap<&str, i32> = HashMap::new();
    for t in &ta {
        *counts.entry(t).or_insert(0) += 1;
    }
    let mut common = 0usize;
    for t in &tb {
        if let Some(c) = counts.get_mut(t) {
            if *c > 0 {
                *c -= 1;
                common += 1;
            }
        }
    }
    (2 * common) as f32 / (ta.len() + tb.len()) as f32
}

/// Similitud combinada (caracteres + tokens) de dos líneas.
pub(super) fn line_similarity(a: &str, b: &str, cheap: bool) -> f32 {
    if a == b {
        return 1.0;
    }
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    similarity_pre(a, b, &ac, &bc, cheap)
}

/// Igual que `line_similarity` pero con los caracteres ya materializados
/// (evita recolectarlos en cada celda de la matriz de alineamiento).
fn similarity_pre(a: &str, b: &str, ac: &[char], bc: &[char], cheap: bool) -> f32 {
    if a == b {
        return 1.0;
    }
    let char_sim = if cheap || ac.len().max(bc.len()) > LONG_LINE_CHARS {
        prefix_suffix_similarity(ac, bc)
    } else {
        char_similarity(ac, bc)
    };
    if char_sim >= MODIFIED_SIMILARITY {
        return char_sim;
    }
    // Criterio complementario: palabras compartidas aunque los caracteres difieran.
    char_sim.max(token_similarity(a, b))
}

/// Alinea un bloque reemplazado emparejando las líneas por similitud real.
/// Las líneas sin relación suficiente quedan como `Removed`/`Added` separadas.
pub(super) fn align_changed(
    old: &[String],
    new: &[String],
    old_line0: usize,
    new_line0: usize,
    rows: &mut Vec<Row>,
    added: &mut usize,
    removed: &mut usize,
) {
    let old: Vec<&str> = old.iter().map(|s| s.as_str()).collect();
    let new: Vec<&str> = new.iter().map(|s| s.as_str()).collect();
    align_strs(&old, &new, old_line0, new_line0, rows, added, removed);
}

fn align_strs(
    old: &[&str],
    new: &[&str],
    old_line0: usize,
    new_line0: usize,
    rows: &mut Vec<Row>,
    added: &mut usize,
    removed: &mut usize,
) {
    if old.is_empty() && new.is_empty() {
        return;
    }
    if old.is_empty() || new.is_empty() || old.len().saturating_mul(new.len()) > MAX_DP_CELLS {
        align_large(old, new, old_line0, new_line0, rows, added, removed);
        return;
    }
    let cheap = old.len() * new.len() > CHEAP_SIM_CELLS;
    let pairs = dp_align(old, new, cheap);
    emit_pairs(old, new, &pairs, old_line0, new_line0, rows, added, removed);
}

/// Alineamiento global por programación dinámica con costes diferenciados:
/// emparejar suma la similitud; insertar/eliminar cuesta `GAP_COST`. Solo se
/// emparejan líneas con similitud >= umbral. Memoria: una matriz de direcciones
/// de `n*m` bytes (acotada por `MAX_DP_CELLS`) y dos filas de puntuación.
fn dp_align(old: &[&str], new: &[&str], cheap: bool) -> Vec<(usize, usize)> {
    let (n, m) = (old.len(), new.len());
    let old_chars: Vec<Vec<char>> = old.iter().map(|s| s.chars().collect()).collect();
    let new_chars: Vec<Vec<char>> = new.iter().map(|s| s.chars().collect()).collect();
    // 0 = par, 1 = eliminar (old), 2 = insertar (new).
    let mut dir = vec![0u8; n * m];
    let mut prev = vec![0f32; m + 1];
    let mut cur = vec![0f32; m + 1];
    for (j, slot) in prev.iter_mut().enumerate().take(m + 1) {
        *slot = -(j as f32) * GAP_COST;
    }
    for i in 1..=n {
        cur[0] = -(i as f32) * GAP_COST;
        for j in 1..=m {
            let sim = similarity_pre(
                old[i - 1],
                new[j - 1],
                &old_chars[i - 1],
                &new_chars[j - 1],
                cheap,
            );
            let mut best = prev[j] - GAP_COST;
            let mut d = 1u8;
            let left = cur[j - 1] - GAP_COST;
            if left > best {
                best = left;
                d = 2;
            }
            if sim >= MODIFIED_SIMILARITY {
                let diag = prev[j - 1] + sim;
                if diag >= best {
                    best = diag;
                    d = 0;
                }
            }
            cur[j] = best;
            dir[(i - 1) * m + (j - 1)] = d;
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let mut pairs = Vec::new();
    let (mut i, mut j) = (n, m);
    while i > 0 && j > 0 {
        match dir[(i - 1) * m + (j - 1)] {
            0 => {
                pairs.push((i - 1, j - 1));
                i -= 1;
                j -= 1;
            }
            1 => i -= 1,
            _ => j -= 1,
        }
    }
    pairs.reverse();
    pairs
}

/// Emite las filas del alineamiento: pares en orden y huecos como líneas
/// eliminadas/agregadas reales (nunca emparejadas por posición).
#[allow(clippy::too_many_arguments)]
fn emit_pairs(
    old: &[&str],
    new: &[&str],
    pairs: &[(usize, usize)],
    old_line0: usize,
    new_line0: usize,
    rows: &mut Vec<Row>,
    added: &mut usize,
    removed: &mut usize,
) {
    let (mut oi, mut nj) = (0usize, 0usize);
    for &(pi, pj) in pairs {
        emit_unpaired(
            &old[oi..pi],
            &new[nj..pj],
            old_line0 + oi,
            new_line0 + nj,
            rows,
            added,
            removed,
        );
        let kind = if old[pi] == new[pj] {
            Kind::Same
        } else {
            Kind::Changed
        };
        rows.push(row(Some(old_line0 + pi), Some(new_line0 + pj), kind));
        if kind == Kind::Changed {
            *removed += 1;
            *added += 1;
        }
        oi = pi + 1;
        nj = pj + 1;
    }
    emit_unpaired(
        &old[oi..],
        &new[nj..],
        old_line0 + oi,
        new_line0 + nj,
        rows,
        added,
        removed,
    );
}

/// Líneas sin pareja: todas las eliminadas primero, luego las agregadas.
fn emit_unpaired(
    old: &[&str],
    new: &[&str],
    old_line0: usize,
    new_line0: usize,
    rows: &mut Vec<Row>,
    added: &mut usize,
    removed: &mut usize,
) {
    for k in 0..old.len() {
        rows.push(row(Some(old_line0 + k), None, Kind::Removed));
        *removed += 1;
    }
    for k in 0..new.len() {
        rows.push(row(None, Some(new_line0 + k), Kind::Added));
        *added += 1;
    }
}

/// Bloques grandes (o con un lado vacío): se dividen por anclajes de líneas
/// idénticas (patience) y cada segmento se alinea con DP si cabe; los segmentos
/// enormes usan una heurística voraz acotada que respeta el umbral de similitud.
fn align_large(
    old: &[&str],
    new: &[&str],
    old_line0: usize,
    new_line0: usize,
    rows: &mut Vec<Row>,
    added: &mut usize,
    removed: &mut usize,
) {
    if old.is_empty() || new.is_empty() {
        emit_unpaired(old, new, old_line0, new_line0, rows, added, removed);
        return;
    }
    let ops = similar::capture_diff_slices(similar::Algorithm::Patience, old, new);
    for op in ops {
        match op {
            similar::DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                for k in 0..len {
                    rows.push(row(
                        Some(old_line0 + old_index + k),
                        Some(new_line0 + new_index + k),
                        Kind::Same,
                    ));
                }
            }
            similar::DiffOp::Delete {
                old_index, old_len, ..
            } => emit_unpaired(
                &old[old_index..old_index + old_len],
                &[],
                old_line0 + old_index,
                new_line0,
                rows,
                added,
                removed,
            ),
            similar::DiffOp::Insert {
                new_index, new_len, ..
            } => emit_unpaired(
                &[],
                &new[new_index..new_index + new_len],
                old_line0,
                new_line0 + new_index,
                rows,
                added,
                removed,
            ),
            similar::DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let o = &old[old_index..old_index + old_len];
                let n = &new[new_index..new_index + new_len];
                if o.len().saturating_mul(n.len()) <= MAX_DP_CELLS {
                    let cheap = o.len() * n.len() > CHEAP_SIM_CELLS;
                    let pairs = dp_align(o, n, cheap);
                    emit_pairs(
                        o,
                        n,
                        &pairs,
                        old_line0 + old_index,
                        new_line0 + new_index,
                        rows,
                        added,
                        removed,
                    );
                } else {
                    align_heuristic(
                        o,
                        n,
                        old_line0 + old_index,
                        new_line0 + new_index,
                        rows,
                        added,
                        removed,
                    );
                }
            }
        }
    }
}

/// Heurística acotada para segmentos enormes: empareja por similitud con una
/// ventana de búsqueda limitada; lo que no tiene relación queda sin emparejar.
fn align_heuristic(
    old: &[&str],
    new: &[&str],
    old_line0: usize,
    new_line0: usize,
    rows: &mut Vec<Row>,
    added: &mut usize,
    removed: &mut usize,
) {
    let (mut i, mut j) = (0usize, 0usize);
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    while i < old.len() && j < new.len() {
        if line_similarity(old[i], new[j], true) >= MODIFIED_SIMILARITY {
            pairs.push((i, j));
            i += 1;
            j += 1;
            continue;
        }
        let skip_old = (i + 1..(i + 1 + LOOKAHEAD).min(old.len()))
            .find(|&k| line_similarity(old[k], new[j], true) >= MODIFIED_SIMILARITY);
        let skip_new = (j + 1..(j + 1 + LOOKAHEAD).min(new.len()))
            .find(|&k| line_similarity(old[i], new[k], true) >= MODIFIED_SIMILARITY);
        match (skip_old, skip_new) {
            (Some(ko), Some(kn)) => {
                if ko - i <= kn - j {
                    i = ko;
                } else {
                    j = kn;
                }
            }
            (Some(ko), None) => i = ko,
            (None, Some(kn)) => j = kn,
            (None, None) => {
                // Sin relación: no se emparejan por posición.
                i += 1;
                j += 1;
            }
        }
    }
    emit_pairs(old, new, &pairs, old_line0, new_line0, rows, added, removed);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn align(old: &[&str], new: &[&str]) -> Vec<Row> {
        let old: Vec<String> = old.iter().map(|s| s.to_string()).collect();
        let new: Vec<String> = new.iter().map(|s| s.to_string()).collect();
        let mut rows = Vec::new();
        let (mut a, mut r) = (0, 0);
        align_changed(&old, &new, 1, 1, &mut rows, &mut a, &mut r);
        rows
    }

    #[test]
    fn lineas_sin_relacion_no_se_emparejan_por_posicion() {
        let rows = align(&["alpha beta", "gamma delta"], &["12345", "abcdef"]);
        assert!(rows.iter().all(|r| r.kind != Kind::Changed));
        assert_eq!(rows.iter().filter(|r| r.kind == Kind::Removed).count(), 2);
        assert_eq!(rows.iter().filter(|r| r.kind == Kind::Added).count(), 2);
    }

    #[test]
    fn empareja_por_similitud_no_por_posicion() {
        // La segunda línea vieja se parece a la primera nueva: deben cruzarse
        // en el alineamiento (emparejarse por contenido, no por índice).
        let rows = align(
            &["funcion alpha()", "funcion beta()"],
            &["funcion beta_modificada()", "otra cosa"],
        );
        let changed: Vec<_> = rows.iter().filter(|r| r.kind == Kind::Changed).collect();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].l, Some(2));
        assert_eq!(changed[0].r, Some(1));
    }

    #[test]
    fn lineas_identificas_dentro_del_bloque_quedan_como_iguales() {
        let rows = align(&["a", "comun", "b"], &["x", "comun", "y"]);
        let same: Vec<_> = rows.iter().filter(|r| r.kind == Kind::Same).collect();
        assert_eq!(same.len(), 1);
        assert_eq!(same[0].l, Some(2));
        assert_eq!(same[0].r, Some(2));
    }

    #[test]
    fn tokens_reordenados_se_emparejan() {
        let rows = align(&["uno dos tres cuatro"], &["cuatro tres dos uno"]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].kind, Kind::Changed);
    }

    #[test]
    fn bloque_grande_usa_anclajes_sin_reventar() {
        let old: Vec<String> = (0..1200).map(|i| format!("linea {i}")).collect();
        let mut new = old.clone();
        new[600] = "linea 600 modificada".into();
        let mut rows = Vec::new();
        let (mut a, mut r) = (0, 0);
        align_changed(&old, &new, 1, 1, &mut rows, &mut a, &mut r);
        assert_eq!(rows.len(), 1200);
        assert_eq!(a, 1);
        assert_eq!(r, 1);
        assert_eq!(rows.iter().filter(|x| x.kind == Kind::Changed).count(), 1);
    }
}
