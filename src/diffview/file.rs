use super::{Caret, DiffView, SemanticBackup, SPAN_CACHE_MAX};
use crate::analysis::{Encoding, Eol, FileInfo};
use crate::highlight::Highlighted;
use std::time::SystemTime;

impl DiffView {
    /// Se puede editar ahora mismo. Los modos semántico, estructural y tabular
    /// son vistas de solo lectura: los buffers originales se conservan.
    pub fn editable_now(&self) -> bool {
        self.editable && !self.semantic && !self.structural && !self.csv_table
    }

    /// Activa o desactiva el diff semántico. Al activarlo, el contenido se
    /// sustituye por su forma canónica (JSON/YAML/TOML ordenados, CSV/TSV
    /// alineados) y la vista pasa a ser de solo lectura. Devuelve si el modo
    /// quedó activo.
    pub fn set_semantic(&mut self, enabled: bool, left_name: &str, right_name: &str) -> bool {
        if enabled == self.semantic {
            return self.semantic;
        }
        if enabled {
            if self.note.is_some() {
                return false;
            }
            // Los modos de vista alternativos son excluyentes entre sí.
            self.structural = false;
            self.struct_diff = None;
            self.csv_table = false;
            self.csv_diff = None;
            self.csv_data = None;
            self.sync_lines_all();
            let Ok((left, right)) = crate::structured_diff::normalize_pair(
                &self.buf_l,
                &self.buf_r,
                left_name,
                right_name,
            ) else {
                return false;
            };
            self.semantic_backup = Some(SemanticBackup {
                lines_l: std::mem::take(&mut self.lines_l),
                lines_r: std::mem::take(&mut self.lines_r),
            });
            self.lines_l = Self::lines_of(&left);
            self.lines_r = Self::lines_of(&right);
            self.semantic = true;
        } else {
            if let Some(backup) = self.semantic_backup.take() {
                self.lines_l = backup.lines_l;
                self.lines_r = backup.lines_r;
            }
            self.semantic = false;
        }
        self.reset_after_semantic_toggle();
        self.recompute();
        self.semantic
    }

    fn reset_after_semantic_toggle(&mut self) {
        self.sel.clear();
        self.anchor = None;
        self.row_sel = false;
        self.nav_row = None;
        self.caret = Caret::default();
        self.focus_editor = false;
        self.typing_time = f64::NEG_INFINITY;
    }

    /// Activa o desactiva la comparación estructural por nodos (JSON, YAML,
    /// TOML o XML). Es una vista de solo lectura con rutas expandibles; la
    /// comparación textual original sigue disponible al desactivarla.
    pub fn set_structural(&mut self, enabled: bool, left_name: &str, right_name: &str) -> bool {
        if enabled == self.structural {
            return self.structural;
        }
        if enabled {
            if self.note.is_some() {
                return false;
            }
            if self.semantic {
                self.set_semantic(false, left_name, right_name);
            }
            self.csv_table = false;
            self.csv_diff = None;
            self.csv_data = None;
            self.sync_lines_all();
            let Ok(tree) =
                crate::structured_tree::diff_texts(&self.buf_l, &self.buf_r, left_name, right_name)
            else {
                return false;
            };
            self.struct_diff = Some(std::sync::Arc::new(tree));
            self.structural = true;
        } else {
            self.structural = false;
            self.struct_diff = None;
        }
        self.reset_after_semantic_toggle();
        self.structural
    }

    /// Activa o desactiva la comparación tabular de CSV/TSV. Los registros se
    /// alinean por las columnas clave (por defecto, la primera columna «id»).
    pub fn set_csv_table(&mut self, enabled: bool, left_name: &str, right_name: &str) -> bool {
        if enabled == self.csv_table {
            return self.csv_table;
        }
        if enabled {
            if self.note.is_some() {
                return false;
            }
            use crate::structured_diff::{detect_kind, StructuredKind};
            let (
                Some(StructuredKind::Csv { delimiter: dl }),
                Some(StructuredKind::Csv { delimiter: dr }),
            ) = (detect_kind(left_name), detect_kind(right_name))
            else {
                return false;
            };
            if self.semantic {
                self.set_semantic(false, left_name, right_name);
            }
            self.structural = false;
            self.struct_diff = None;
            self.sync_lines_all();
            let (l, r) = crate::csv_table::parse_pair(&self.buf_l, &self.buf_r, dl, dr);
            if l.rows.len() > crate::csv_table::MAX_ROWS
                || r.rows.len() > crate::csv_table::MAX_ROWS
            {
                return false;
            }
            let mut columns = l.header.clone();
            for name in &r.header {
                if !columns.iter().any(|c| c == name) {
                    columns.push(name.clone());
                }
            }
            self.csv_keys = crate::csv_table::default_keys(&columns);
            let diff = crate::csv_table::diff_tables(&l, &r, &self.csv_keys);
            self.csv_data = Some((l, r));
            self.csv_diff = Some(std::sync::Arc::new(diff));
            self.csv_table = true;
        } else {
            self.csv_table = false;
            self.csv_diff = None;
            self.csv_data = None;
        }
        self.reset_after_semantic_toggle();
        self.csv_table
    }

    /// Cambia las columnas clave de la vista tabular y recalcula el alineamiento
    /// de registros sin volver a parsear los archivos.
    pub fn set_csv_keys(&mut self, keys: Vec<usize>) {
        if !self.csv_table || keys == self.csv_keys {
            return;
        }
        if let Some((l, r)) = &self.csv_data {
            let diff = crate::csv_table::diff_tables(l, r, &keys);
            self.csv_keys = keys;
            self.csv_diff = Some(std::sync::Arc::new(diff));
        }
    }

    /// Se guardó un lado: ya no hay cambios pendientes en él.
    pub fn mark_saved(&mut self, left: bool) {
        self.sync_lines_all();
        let enc = self.encoding(left);
        if left {
            self.saved_buf_l = self.buf_l.clone();
            self.saved_eol_l = self.eol_l;
            self.saved_trail_l = self.trail_l;
            self.saved_encoding_l = enc;
            self.exists_l = true;
        } else {
            self.saved_buf_r = self.buf_r.clone();
            self.saved_eol_r = self.eol_r;
            self.saved_trail_r = self.trail_r;
            self.saved_encoding_r = enc;
            self.exists_r = true;
        }
        self.refresh_dirty();
        // Lo guardado se deshace desde el historial de guardados, no desde aquí.
        self.history.clear();
        self.future.clear();
        self.typing_time = f64::NEG_INFINITY;

        // Los metadatos pasan a reflejar lo que se escribió.
        let len = self
            .try_bytes(left)
            .map(|b| b.len() as u64)
            .unwrap_or_else(|_| self.bytes(left).len() as u64);
        let (n, eol, trail) = if left {
            (self.lines_l.len(), self.eol_l, self.trail_l)
        } else {
            (self.lines_r.len(), self.eol_r, self.trail_r)
        };
        let has_eol = n > 1 || (n == 1 && trail);
        let new_eol = if has_eol {
            Eol::from_style(eol)
        } else {
            Eol::Sin
        };
        let now = SystemTime::now();
        let slot = if left {
            &mut self.info_l
        } else {
            &mut self.info_r
        };
        match slot.as_mut() {
            Some(i) => {
                i.eol = new_eol;
                i.final_newline = trail && n > 0;
                i.stat.size = len;
                i.stat.modified = Some(now);
                i.lines = n;
                i.encoding = enc;
                i.utf8 = enc.is_utf8();
                i.bom = matches!(enc, Encoding::Utf8Bom);
            }
            None => {
                *slot = Some(FileInfo {
                    stat: crate::analysis::FileStat {
                        size: len,
                        modified: Some(now),
                        mode: None,
                    },
                    eol: new_eol,
                    final_newline: trail && n > 0,
                    bom: matches!(enc, Encoding::Utf8Bom),
                    utf8: enc.is_utf8(),
                    encoding: enc,
                    lines: n,
                });
            }
        }
    }

    // ───────────── Metadatos y saltos de línea ─────────────

    /// Sustituye el contenido de un lado con lo que hay ahora en disco.
    /// El otro lado conserva sus ediciones y su estado «sin guardar».
    pub fn reload_side(
        &mut self,
        left: bool,
        text: &str,
        exists: bool,
        info: Option<FileInfo>,
        encoding: Encoding,
    ) {
        if self.semantic {
            self.set_semantic(false, "", "");
        }
        self.structural = false;
        self.struct_diff = None;
        self.csv_table = false;
        self.csv_diff = None;
        self.csv_data = None;
        self.sync_lines_all();
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let trail = text.ends_with('\n');
        let lines = Self::lines_of(text);
        if left {
            self.lines_l = lines;
            self.eol_l = eol;
            self.trail_l = trail;
            self.saved_eol_l = eol;
            self.saved_trail_l = trail;
            self.saved_encoding_l = encoding;
            self.encoding_l = encoding;
            self.exists_l = exists;
            self.info_l = info;
            self.applied_l.clear();
        } else {
            self.lines_r = lines;
            self.eol_r = eol;
            self.trail_r = trail;
            self.saved_eol_r = eol;
            self.saved_trail_r = trail;
            self.saved_encoding_r = encoding;
            self.encoding_r = encoding;
            self.exists_r = exists;
            self.info_r = info;
            self.applied_r.clear();
        }
        self.refresh_buffers();
        // Solo el lado recargado pasa a ser la nueva referencia sin cambios.
        if left {
            self.saved_buf_l = self.buf_l.clone();
        } else {
            self.saved_buf_r = self.buf_r.clone();
        }
        self.refresh_dirty();
        self.sel.clear();
        self.anchor = None;
        self.nav_row = None;
        self.history.clear();
        self.future.clear();
        self.typing_time = f64::NEG_INFINITY;
        self.edit_version = self.edit_version.wrapping_add(1);
        self.clamp_caret();
        self.recompute();
    }

    pub fn info(&self, left: bool) -> Option<&FileInfo> {
        if left {
            self.info_l.as_ref()
        } else {
            self.info_r.as_ref()
        }
    }

    /// Codificación con la que se guardará (o se guardó) el lado indicado.
    pub fn encoding(&self, left: bool) -> Encoding {
        if left {
            self.encoding_l
        } else {
            self.encoding_r
        }
    }

    /// ¿La codificación elegida difiere de la que tenía el archivo al cargar/guardar?
    pub fn encoding_changed(&self, left: bool) -> bool {
        if left {
            self.encoding_l != self.saved_encoding_l
        } else {
            self.encoding_r != self.saved_encoding_r
        }
    }

    /// Fija la codificación detectada al abrir la pestaña sin marcarla como cambio.
    pub fn set_file_encodings(&mut self, left: Option<Encoding>, right: Option<Encoding>) {
        self.encoding_l = left.unwrap_or(Encoding::Utf8);
        self.encoding_r = right.unwrap_or(Encoding::Utf8);
        self.saved_encoding_l = self.encoding_l;
        self.saved_encoding_r = self.encoding_r;
        if let Some(i) = self.info_l.as_mut() {
            i.encoding = self.encoding_l;
            i.utf8 = self.encoding_l.is_utf8();
            i.bom = matches!(self.encoding_l, Encoding::Utf8Bom);
        }
        if let Some(i) = self.info_r.as_mut() {
            i.encoding = self.encoding_r;
            i.utf8 = self.encoding_r.is_utf8();
            i.bom = matches!(self.encoding_r, Encoding::Utf8Bom);
        }
        self.refresh_dirty();
    }

    /// Cambia la codificación con la que se guardará un lado.
    pub fn set_encoding(&mut self, left: bool, encoding: Encoding) {
        if self.encoding(left) == encoding {
            return;
        }
        if left {
            self.encoding_l = encoding;
            if let Some(i) = self.info_l.as_mut() {
                i.encoding = encoding;
                i.utf8 = encoding.is_utf8();
                i.bom = matches!(encoding, Encoding::Utf8Bom);
            }
        } else {
            self.encoding_r = encoding;
            if let Some(i) = self.info_r.as_mut() {
                i.encoding = encoding;
                i.utf8 = encoding.is_utf8();
                i.bom = matches!(encoding, Encoding::Utf8Bom);
            }
        }
        self.refresh_dirty();
    }

    pub fn dirty(&self, left: bool) -> bool {
        if left {
            self.dirty_l
        } else {
            self.dirty_r
        }
    }

    /// Estilo de saltos de línea que tiene (o tendrá al guardar) el lado indicado.
    pub fn eol_now(&self, left: bool) -> Option<Eol> {
        let info = self.info(left)?;
        if self.dirty(left) {
            let n = if left {
                self.lines_l.len()
            } else {
                self.lines_r.len()
            };
            let trail = if left { self.trail_l } else { self.trail_r };
            if n > 1 || (n == 1 && trail) {
                return Some(Eol::from_style(if left { self.eol_l } else { self.eol_r }));
            }
            return Some(Eol::Sin);
        }
        Some(info.eol)
    }

    /// ¿Termina con salto de línea (ahora, o al guardar)?
    pub fn final_newline_now(&self, left: bool) -> Option<bool> {
        let info = self.info(left)?;
        if self.dirty(left) {
            Some(if left { self.trail_l } else { self.trail_r })
        } else {
            Some(info.final_newline)
        }
    }

    /// Qué metadatos difieren entre los dos archivos (vacío si falta alguno de los dos).
    pub fn meta_diffs(&self) -> Vec<&'static str> {
        let (Some(a), Some(b)) = (&self.info_l, &self.info_r) else {
            return vec![];
        };
        let mut out = vec![];
        if self.content_differs() {
            out.push(crate::i18n::tr("contenido"));
        }
        if let (Some(x), Some(y)) = (self.eol_now(true), self.eol_now(false)) {
            if x.class() != y.class() {
                out.push(crate::i18n::tr("saltos de línea"));
            }
        }
        if let (Some(x), Some(y)) = (self.final_newline_now(true), self.final_newline_now(false)) {
            if x != y {
                out.push(crate::i18n::tr("salto de línea final"));
            }
        }
        if a.encoding != b.encoding {
            out.push(crate::i18n::tr("codificación"));
        }
        if a.stat.size != b.stat.size {
            out.push(crate::i18n::tr("tamaño"));
        }
        if let (Some(x), Some(y)) = (a.stat.mode, b.stat.mode) {
            if x != y {
                out.push(crate::i18n::tr("permisos"));
            }
        }
        if let (Some(x), Some(y)) = (a.stat.modified, b.stat.modified) {
            if x != y {
                out.push(crate::i18n::tr("fecha de modificación"));
            }
        }
        out
    }

    /// ¿El texto de ambos lados difiere más allá del estilo y el salto final de
    /// línea? Los buffers del visor usan LF y conservan el salto final según
    /// `trail_*`; se ignora un único salto final, pero no líneas vacías extra.
    pub fn content_differs(&self) -> bool {
        let a = self.buf_l.strip_suffix('\n').unwrap_or(&self.buf_l);
        let b = self.buf_r.strip_suffix('\n').unwrap_or(&self.buf_r);
        a != b
    }

    /// Convierte el lado indicado a otro estilo de saltos de línea (se aplica al guardar).
    pub fn set_eol(&mut self, left: bool, eol: &'static str) {
        let cur = if left { self.eol_l } else { self.eol_r };
        let uniform = self
            .info(left)
            .is_none_or(|i| i.eol == Eol::from_style(eol) || i.eol == Eol::Sin);
        if cur == eol && uniform {
            return;
        }
        self.push_history();
        if left {
            self.eol_l = eol;
        } else {
            self.eol_r = eol;
        }
        self.refresh_dirty();
    }

    /// Pone o quita el salto de línea del final del archivo (se aplica al guardar).
    pub fn set_trailing(&mut self, left: bool, on: bool) {
        let cur = if left { self.trail_l } else { self.trail_r };
        if cur == on {
            return;
        }
        self.push_history();
        if left {
            self.trail_l = on;
        } else {
            self.trail_r = on;
        }
        // El salto final es parte del texto que se guarda: se regenera el buffer.
        self.refresh_buffers();
        self.refresh_dirty();
        self.recompute();
        self.edit_version = self.edit_version.wrapping_add(1);
    }

    pub(super) fn push_history(&mut self) {
        let snap = self.snap();
        self.history.push(snap);
        self.trim_history();
        self.future.clear();
        // La siguiente edición de texto abre una ráfaga nueva de deshacer.
        self.typing_time = f64::NEG_INFINITY;
    }

    // ───────────── Resaltado de sintaxis ─────────────

    /// Guarda los colores calculados al cargar los archivos.
    pub fn set_highlight(&mut self, l: Option<Highlighted>, r: Option<Highlighted>) {
        self.span_cache.clear();
        if let Some(h) = l {
            self.syntax_l = Some(h.syntax);
            for (text, spans) in self.lines_l.iter().zip(h.lines) {
                if self.span_cache.len() >= SPAN_CACHE_MAX {
                    break;
                }
                self.span_cache.insert(text.clone(), spans);
            }
        }
        if let Some(h) = r {
            self.syntax_r = Some(h.syntax);
            for (text, spans) in self.lines_r.iter().zip(h.lines) {
                if self.span_cache.len() >= SPAN_CACHE_MAX {
                    break;
                }
                self.span_cache.insert(text.clone(), spans);
            }
        }
        self.rebuild_spans();
    }

    /// Asocia a cada línea actual los colores de esa misma línea (sin volver a analizar:
    /// las líneas que pasan de un lado a otro conservan su resaltado).
    pub(super) fn rebuild_spans(&mut self) {
        if self.span_cache.is_empty() {
            self.spans_l.clear();
            self.spans_r.clear();
            return;
        }
        self.spans_l = self
            .lines_l
            .iter()
            .map(|t| self.span_cache.get(t).cloned())
            .collect();
        self.spans_r = self
            .lines_r
            .iter()
            .map(|t| self.span_cache.get(t).cloned())
            .collect();
    }

    /// Contenido del lado indicado listo para escribir en disco, en UTF-8.
    /// Para guardar se usa [`Self::try_bytes`], que respeta la codificación.
    pub fn bytes(&self, left: bool) -> Vec<u8> {
        self.try_bytes(left).unwrap_or_else(|_| {
            let (buf, eol) = if left {
                (&self.buf_l, self.eol_l)
            } else {
                (&self.buf_r, self.eol_r)
            };
            if eol == "\n" {
                buf.clone().into_bytes()
            } else {
                buf.replace('\n', eol).into_bytes()
            }
        })
    }

    /// Codifica el contenido del lado indicado en su codificación actual.
    /// Devuelve error si algún carácter no se puede representar, para no
    /// corromper el archivo al guardar.
    pub fn try_bytes(&self, left: bool) -> Result<Vec<u8>, String> {
        let (buf, eol, enc) = if left {
            (&self.buf_l, self.eol_l, self.encoding_l)
        } else {
            (&self.buf_r, self.eol_r, self.encoding_r)
        };
        let text = if eol == "\n" {
            buf.clone()
        } else {
            buf.replace('\n', eol)
        };
        enc.encode(&text)
    }
}
