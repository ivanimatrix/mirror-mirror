//! Resaltado de sintaxis según el tipo de archivo (motor `syntect`).

use eframe::egui::Color32;
use std::sync::{Arc, OnceLock};
use syntect::{
    easy::HighlightLines, highlighting::ThemeSet, parsing::SyntaxSet, util::LinesWithEndings,
};

/// Un trozo de línea con su color en el tema oscuro y en el claro.
pub struct Span {
    pub text: String,
    pub dark: Color32,
    pub light: Color32,
}

pub type Line = Arc<Vec<Span>>;

pub struct Highlighted {
    /// Nombre del lenguaje detectado (por ejemplo «Rust»).
    pub syntax: String,
    /// Un elemento por línea del archivo.
    pub lines: Vec<Line>,
}

/// Por encima de estos límites no se resalta (sería demasiado lento).
const MAX_BYTES: usize = 1_500_000;
const MAX_LINES: usize = 40_000;

fn sets() -> &'static (SyntaxSet, ThemeSet) {
    static SETS: OnceLock<(SyntaxSet, ThemeSet)> = OnceLock::new();
    SETS.get_or_init(|| {
        (
            SyntaxSet::load_defaults_newlines(),
            ThemeSet::load_defaults(),
        )
    })
}

/// Carga el motor de resaltado en segundo plano para que el primer uso sea rápido.
pub fn prewarm() {
    std::thread::spawn(|| {
        let _ = sets();
    });
}

/// Resalta `text` según la extensión (o el nombre) de `file_name`. `None` si el tipo
/// no se reconoce o el archivo es demasiado grande.
pub fn highlight(text: &str, file_name: &str) -> Option<Highlighted> {
    if text.len() > MAX_BYTES {
        return None;
    }
    let (ss, ts) = sets();
    let ext = std::path::Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    let syntax = ss
        .find_syntax_by_extension(ext)
        .or_else(|| ss.find_syntax_by_extension(file_name))
        .or_else(|| {
            text.lines()
                .next()
                .and_then(|l| ss.find_syntax_by_first_line(l))
        })?;
    if syntax.name == "Plain Text" {
        return None;
    }
    let dark = ts.themes.get("base16-ocean.dark")?;
    let light = ts.themes.get("InspiredGitHub")?;
    let mut hd = HighlightLines::new(syntax, dark);
    let mut hl = HighlightLines::new(syntax, light);

    let mut lines: Vec<Line> = Vec::new();
    for line in LinesWithEndings::from(text) {
        if lines.len() >= MAX_LINES {
            return None;
        }
        let a = hd.highlight_line(line, ss).ok()?;
        let b = hl.highlight_line(line, ss).ok()?;
        let same = a.len() == b.len();
        let spans: Vec<Span> = a
            .iter()
            .enumerate()
            .filter_map(|(k, (sa, t))| {
                let t = t.trim_end_matches(['\n', '\r']);
                if t.is_empty() {
                    return None;
                }
                let ca = sa.foreground;
                let cb = if same { b[k].0.foreground } else { ca };
                Some(Span {
                    text: t.to_string(),
                    dark: Color32::from_rgb(ca.r, ca.g, ca.b),
                    light: Color32::from_rgb(cb.r, cb.g, cb.b),
                })
            })
            .collect();
        lines.push(Arc::new(spans));
    }
    Some(Highlighted {
        syntax: syntax.name.clone(),
        lines,
    })
}
