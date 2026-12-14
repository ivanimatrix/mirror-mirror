//! Resaltado intralínea real: múltiples segmentos de diferencia por línea.
//!
//! Estrategia: diff de tokens (palabras, espacios y puntuación) con `similar`
//! (Myers) y refinado por caracteres dentro de cada token reemplazado. El
//! resultado es un modelo reutilizable de segmentos (`DiffSpan`) que consumen
//! las tres vistas, con o sin word wrap y compatible con el resaltado sintáctico.

use std::sync::Arc;

/// Tipo de segmento intralínea.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanKind {
    Unchanged,
    Added,
    Removed,
    Changed,
}

/// Segmento de una línea en índices de caracteres `[start, end)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffSpan {
    pub start: usize,
    pub end: usize,
    pub kind: SpanKind,
}

/// Líneas más largas que esto no se analizan token a token (fallback barato).
const MAX_LINE_CHARS: usize = 2000;
/// Máximo de tokens por línea antes de usar el fallback.
const MAX_TOKENS: usize = 512;
/// Entradas máximas de la caché de segmentos por vista.
const INTRA_CACHE_MAX: usize = 8192;

/// Token con su rango de caracteres dentro de la línea.
struct Token<'a> {
    start: usize,
    end: usize,
    text: &'a str,
}

/// Divide en palabras (alfanuméricas + `_`), tramos de espacios y caracteres
/// de puntuación individuales. Los índices son de caracteres, no bytes.
fn tokenize(s: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut chars = s.char_indices().peekable();
    let mut n = 0usize;
    while let Some((byte, c)) = chars.next() {
        let start = n;
        n += 1;
        if c.is_alphanumeric() || c == '_' {
            let mut end_byte = byte + c.len_utf8();
            while let Some(&(b2, c2)) = chars.peek() {
                if c2.is_alphanumeric() || c2 == '_' {
                    chars.next();
                    end_byte = b2 + c2.len_utf8();
                    n += 1;
                } else {
                    break;
                }
            }
            out.push(Token {
                start,
                end: n,
                text: &s[byte..end_byte],
            });
        } else if c.is_whitespace() {
            let mut end_byte = byte + c.len_utf8();
            while let Some(&(b2, c2)) = chars.peek() {
                if c2.is_whitespace() {
                    chars.next();
                    end_byte = b2 + c2.len_utf8();
                    n += 1;
                } else {
                    break;
                }
            }
            out.push(Token {
                start,
                end: n,
                text: &s[byte..end_byte],
            });
        } else {
            out.push(Token {
                start,
                end: n,
                text: &s[byte..byte + c.len_utf8()],
            });
        }
        if out.len() > MAX_TOKENS {
            return out;
        }
    }
    out
}

/// Segmentos de diferencia de dos líneas modificadas. Devuelve la segmentación
/// completa de cada lado (incluidos los tramos `Unchanged`).
pub fn intra_line_spans(a: &str, b: &str) -> (Vec<DiffSpan>, Vec<DiffSpan>) {
    if a == b {
        return (vec![unchanged(a)], vec![unchanged(b)]);
    }
    let na = a.chars().count();
    let nb = b.chars().count();
    if na > MAX_LINE_CHARS || nb > MAX_LINE_CHARS {
        return fallback(a, b, na, nb);
    }
    let ta = tokenize(a);
    let tb = tokenize(b);
    if ta.len() > MAX_TOKENS || tb.len() > MAX_TOKENS {
        return fallback(a, b, na, nb);
    }
    let sa: Vec<&str> = ta.iter().map(|t| t.text).collect();
    let sb: Vec<&str> = tb.iter().map(|t| t.text).collect();
    let mut ma: Vec<DiffSpan> = Vec::new();
    let mut mb: Vec<DiffSpan> = Vec::new();
    for op in similar::capture_diff_slices(similar::Algorithm::Myers, &sa, &sb) {
        match op {
            similar::DiffOp::Equal { .. } => {}
            similar::DiffOp::Delete {
                old_index, old_len, ..
            } => mark_tokens(&ta, old_index, old_len, SpanKind::Removed, &mut ma),
            similar::DiffOp::Insert {
                new_index, new_len, ..
            } => mark_tokens(&tb, new_index, new_len, SpanKind::Added, &mut mb),
            similar::DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                if old_len == new_len {
                    // Refinado por caracteres dentro de cada token emparejado.
                    for k in 0..old_len {
                        refine_token(&ta[old_index + k], &tb[new_index + k], &mut ma, &mut mb);
                    }
                } else {
                    mark_tokens(&ta, old_index, old_len, SpanKind::Changed, &mut ma);
                    mark_tokens(&tb, new_index, new_len, SpanKind::Changed, &mut mb);
                }
            }
        }
    }
    (fill_unchanged(ma, na), fill_unchanged(mb, nb))
}

fn unchanged(s: &str) -> DiffSpan {
    DiffSpan {
        start: 0,
        end: s.chars().count(),
        kind: SpanKind::Unchanged,
    }
}

/// Fallback para líneas enormes o con demasiados tokens: prefijo y sufijo
/// comunes, un único tramo modificado por lado (acotado y barato).
fn fallback(a: &str, b: &str, na: usize, nb: usize) -> (Vec<DiffSpan>, Vec<DiffSpan>) {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let mut pre = 0;
    while pre < na.min(nb) && ac[pre] == bc[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < na.min(nb) - pre && ac[na - 1 - suf] == bc[nb - 1 - suf] {
        suf += 1;
    }
    let sa = if pre < na - suf {
        vec![DiffSpan {
            start: pre,
            end: na - suf,
            kind: SpanKind::Changed,
        }]
    } else {
        vec![]
    };
    let sb = if pre < nb - suf {
        vec![DiffSpan {
            start: pre,
            end: nb - suf,
            kind: SpanKind::Changed,
        }]
    } else {
        vec![]
    };
    (fill_unchanged(sa, na), fill_unchanged(sb, nb))
}

fn mark_tokens(
    tokens: &[Token<'_>],
    index: usize,
    len: usize,
    kind: SpanKind,
    out: &mut Vec<DiffSpan>,
) {
    if len == 0 {
        return;
    }
    out.push(DiffSpan {
        start: tokens[index].start,
        end: tokens[index + len - 1].end,
        kind,
    });
}

/// Refina un par de tokens reemplazados: solo la parte central que difiere
/// queda marcada; el prefijo y el sufijo comunes no se resaltan.
fn refine_token(a: &Token<'_>, b: &Token<'_>, ma: &mut Vec<DiffSpan>, mb: &mut Vec<DiffSpan>) {
    let ac: Vec<char> = a.text.chars().collect();
    let bc: Vec<char> = b.text.chars().collect();
    let (na, nb) = (ac.len(), bc.len());
    let mut pre = 0;
    while pre < na.min(nb) && ac[pre] == bc[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < na.min(nb) - pre && ac[na - 1 - suf] == bc[nb - 1 - suf] {
        suf += 1;
    }
    let (a0, a1) = (a.start + pre, a.end - suf);
    let (b0, b1) = (b.start + pre, b.end - suf);
    match (a1 > a0, b1 > b0) {
        (true, true) => {
            ma.push(DiffSpan {
                start: a0,
                end: a1,
                kind: SpanKind::Changed,
            });
            mb.push(DiffSpan {
                start: b0,
                end: b1,
                kind: SpanKind::Changed,
            });
        }
        (true, false) => ma.push(DiffSpan {
            start: a0,
            end: a1,
            kind: SpanKind::Removed,
        }),
        (false, true) => mb.push(DiffSpan {
            start: b0,
            end: b1,
            kind: SpanKind::Added,
        }),
        (false, false) => {}
    }
}

/// Ordena, fusiona tramos adyacentes del mismo tipo y rellena los huecos como
/// `Unchanged` para cubrir la línea completa.
fn fill_unchanged(mut marks: Vec<DiffSpan>, len: usize) -> Vec<DiffSpan> {
    marks.sort_by_key(|s| (s.start, s.end));
    let mut merged: Vec<DiffSpan> = Vec::new();
    for s in marks {
        if s.start >= s.end {
            continue;
        }
        match merged.last_mut() {
            Some(last) if last.kind == s.kind && s.start <= last.end => {
                last.end = last.end.max(s.end);
            }
            _ => merged.push(s),
        }
    }
    let mut out = Vec::new();
    let mut pos = 0usize;
    for s in merged {
        let start = s.start.min(len);
        let end = s.end.min(len);
        if start > pos {
            out.push(DiffSpan {
                start: pos,
                end: start,
                kind: SpanKind::Unchanged,
            });
        }
        if end > start {
            out.push(DiffSpan {
                start,
                end,
                kind: s.kind,
            });
            pos = end;
        }
    }
    if pos < len {
        out.push(DiffSpan {
            start: pos,
            end: len,
            kind: SpanKind::Unchanged,
        });
    }
    out
}

impl super::DiffView {
    /// Segmentos intralínea de una fila modificada, con caché por contenido.
    /// Solo se calcula para las filas que se dibujan (bajo demanda).
    pub(super) fn intra_spans(&self, a: &str, b: &str) -> (Arc<Vec<DiffSpan>>, Arc<Vec<DiffSpan>>) {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let hash = |s: &str| {
            let mut h = DefaultHasher::new();
            s.hash(&mut h);
            h.finish()
        };
        let key = (hash(a), hash(b));
        if let Some(hit) = self.intra_cache.borrow().get(&key) {
            return (Arc::clone(&hit.0), Arc::clone(&hit.1));
        }
        let (sa, sb) = intra_line_spans(a, b);
        let out = (Arc::new(sa), Arc::new(sb));
        let mut cache = self.intra_cache.borrow_mut();
        if cache.len() >= INTRA_CACHE_MAX {
            cache.clear();
        }
        cache.insert(key, (Arc::clone(&out.0), Arc::clone(&out.1)));
        out
    }
}

/// Rectángulos de resaltado (en píxeles, relativos al inicio del texto) de los
/// segmentos que no son `Unchanged`, para el pintado sin word wrap.
pub(super) fn span_rects(
    text: &str,
    spans: &[DiffSpan],
    cw: f32,
    color: eframe::egui::Color32,
) -> Vec<(f32, f32, eframe::egui::Color32)> {
    spans
        .iter()
        .filter(|s| s.kind != SpanKind::Unchanged && s.end > s.start)
        .map(|s| {
            let x0 = super::col_to_x(text, s.start, cw);
            let x1 = super::col_to_x(text, s.end, cw);
            (x0, x1.max(x0 + 2.0), color)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff_kinds(spans: &[DiffSpan]) -> Vec<(usize, usize, SpanKind)> {
        spans
            .iter()
            .filter(|s| s.kind != SpanKind::Unchanged)
            .map(|s| (s.start, s.end, s.kind))
            .collect()
    }

    #[test]
    fn una_modificacion() {
        let (a, b) = intra_line_spans("hola mundo", "hola Mundo");
        assert_eq!(diff_kinds(&a), vec![(5, 6, SpanKind::Changed)]);
        assert_eq!(diff_kinds(&b), vec![(5, 6, SpanKind::Changed)]);
    }

    #[test]
    fn varias_modificaciones_separadas() {
        let (a, b) = intra_line_spans("uno dos tres cuatro", "UNO dos TRES cuatro");
        assert_eq!(
            diff_kinds(&a),
            vec![(0, 3, SpanKind::Changed), (8, 12, SpanKind::Changed)]
        );
        assert_eq!(
            diff_kinds(&b),
            vec![(0, 3, SpanKind::Changed), (8, 12, SpanKind::Changed)]
        );
        // El texto idéntico no se resalta.
        assert!(a
            .iter()
            .any(|s| s.kind == SpanKind::Unchanged && s.start == 3 && s.end == 8));
    }

    #[test]
    fn insercion_y_eliminacion_dentro_de_la_linea() {
        let (a, b) = intra_line_spans("a b c", "a x b c");
        assert!(diff_kinds(&a).is_empty(), "nada eliminado: {a:?}");
        assert_eq!(diff_kinds(&b), vec![(2, 4, SpanKind::Added)]);
        let (a, b) = intra_line_spans("a x b c", "a b c");
        assert_eq!(diff_kinds(&a), vec![(2, 4, SpanKind::Removed)]);
        assert!(diff_kinds(&b).is_empty());
    }

    #[test]
    fn unicode_limites_validos() {
        let (a, b) = intra_line_spans("año nuevo", "año viejo");
        assert_eq!(diff_kinds(&a), vec![(4, 8, SpanKind::Changed)]);
        assert_eq!(diff_kinds(&b), vec![(4, 8, SpanKind::Changed)]);
        let (a, b) = intra_line_spans("café ☕", "café 🍵");
        assert_eq!(diff_kinds(&a), vec![(5, 6, SpanKind::Changed)]);
        assert_eq!(diff_kinds(&b), vec![(5, 6, SpanKind::Changed)]);
    }

    #[test]
    fn texto_identico_no_resalta() {
        let (a, b) = intra_line_spans("igual", "igual");
        assert!(diff_kinds(&a).is_empty());
        assert!(diff_kinds(&b).is_empty());
    }

    #[test]
    fn linea_muy_larga_usa_fallback_acotado() {
        let a = format!("{}x{}", "a".repeat(3000), "z".repeat(3000));
        let b = format!("{}y{}", "a".repeat(3000), "z".repeat(3000));
        let (sa, sb) = intra_line_spans(&a, &b);
        assert_eq!(diff_kinds(&sa), vec![(3000, 3001, SpanKind::Changed)]);
        assert_eq!(diff_kinds(&sb), vec![(3000, 3001, SpanKind::Changed)]);
    }

    #[test]
    fn refinement_dentro_de_un_token() {
        // «valor1» → «valor2»: solo el dígito final debe resaltarse.
        let (a, b) = intra_line_spans("x = valor1;", "x = valor2;");
        assert_eq!(diff_kinds(&a), vec![(9, 10, SpanKind::Changed)]);
        assert_eq!(diff_kinds(&b), vec![(9, 10, SpanKind::Changed)]);
    }

    #[test]
    fn segmentos_cubren_toda_la_linea() {
        let (a, b) = intra_line_spans("uno dos tres", "uno DOS tres cuatro");
        for (spans, len) in [(&a, 12usize), (&b, 19usize)] {
            let mut pos = 0;
            for s in spans {
                assert_eq!(s.start, pos);
                assert!(s.end > s.start);
                pos = s.end;
            }
            assert_eq!(pos, len);
        }
    }
}
