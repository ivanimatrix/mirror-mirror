//! Internacionalización de la interfaz.
//!
//! Las claves del diccionario son los textos originales en español. Así, el
//! idioma por defecto no necesita traducción y cualquier texto nuevo sigue
//! funcionando aunque todavía no tenga entrada en los demás idiomas.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

/// Idiomas disponibles en la aplicación.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Es,
    En,
    Fr,
    Pt,
}

impl Language {
    /// Todos los idiomas, en el orden en que se muestran en Preferencias.
    pub const ALL: [Language; 4] = [Language::Es, Language::En, Language::Fr, Language::Pt];

    /// Código corto del idioma.
    pub const fn code(self) -> &'static str {
        match self {
            Language::Es => "es",
            Language::En => "en",
            Language::Fr => "fr",
            Language::Pt => "pt",
        }
    }

    /// Nombre del idioma en su propia lengua.
    pub const fn native_name(self) -> &'static str {
        match self {
            Language::Es => "Español",
            Language::En => "English",
            Language::Fr => "Français",
            Language::Pt => "Português",
        }
    }

    fn index(self) -> u8 {
        match self {
            Language::Es => 0,
            Language::En => 1,
            Language::Fr => 2,
            Language::Pt => 3,
        }
    }

    fn from_index(index: u8) -> Self {
        match index {
            1 => Language::En,
            2 => Language::Fr,
            3 => Language::Pt,
            _ => Language::Es,
        }
    }
}

static CURRENT_LANGUAGE: AtomicU8 = AtomicU8::new(0);

/// Establece el idioma activo de la interfaz.
pub fn set_language(language: Language) {
    CURRENT_LANGUAGE.store(language.index(), Ordering::Relaxed);
}

/// Idioma activo de la interfaz.
pub fn language() -> Language {
    Language::from_index(CURRENT_LANGUAGE.load(Ordering::Relaxed))
}

fn dictionary(language: Language) -> Option<&'static HashMap<String, String>> {
    static EN: OnceLock<HashMap<String, String>> = OnceLock::new();
    static FR: OnceLock<HashMap<String, String>> = OnceLock::new();
    static PT: OnceLock<HashMap<String, String>> = OnceLock::new();
    match language {
        Language::Es => None,
        Language::En => Some(EN.get_or_init(|| {
            serde_json::from_str(include_str!("../assets/i18n/en.json")).unwrap_or_default()
        })),
        Language::Fr => Some(FR.get_or_init(|| {
            serde_json::from_str(include_str!("../assets/i18n/fr.json")).unwrap_or_default()
        })),
        Language::Pt => Some(PT.get_or_init(|| {
            serde_json::from_str(include_str!("../assets/i18n/pt.json")).unwrap_or_default()
        })),
    }
}

/// Traduce un texto al idioma activo. Si no hay traducción, devuelve el texto
/// original (español).
pub fn tr<'a>(text: &'a str) -> &'a str {
    let language = language();
    if language == Language::Es {
        return text;
    }
    dictionary(language)
        .and_then(|entries| entries.get(text))
        .map(String::as_str)
        .unwrap_or(text)
}

/// Traduce una plantilla con marcadores `{}` o `{nombre}` y sustituye cada
/// marcador por el valor ya formateado que recibe en `args`.
pub fn format_named(template: &str, args: &[(&str, String)]) -> String {
    let translated = tr(template);
    let mut out = String::with_capacity(translated.len());
    let mut chars = translated.chars().peekable();
    let mut next_positional = 0usize;

    while let Some(c) = chars.next() {
        match c {
            '{' => {
                if chars.peek() == Some(&'{') {
                    chars.next();
                    out.push('{');
                    continue;
                }
                let mut token = String::new();
                let mut closed = false;
                while let Some(next) = chars.next() {
                    if next == '}' {
                        closed = true;
                        break;
                    }
                    token.push(next);
                }
                if !closed {
                    out.push('{');
                    out.push_str(&token);
                    continue;
                }
                let name = token.split(':').next().unwrap_or("").trim();
                let value = if name.is_empty() {
                    let index = next_positional;
                    next_positional += 1;
                    lookup_arg(args, &format!("_{index}"), Some(index))
                } else if let Ok(index) = name.parse::<usize>() {
                    next_positional = index + 1;
                    lookup_arg(args, &format!("_{index}"), Some(index))
                } else {
                    lookup_arg(args, name, None)
                };
                if let Some(value) = value {
                    out.push_str(value);
                }
            }
            '}' => {
                if chars.peek() == Some(&'}') {
                    chars.next();
                    out.push('}');
                } else {
                    out.push('}');
                }
            }
            _ => out.push(c),
        }
    }

    out
}

fn lookup_arg<'a>(args: &'a [(&str, String)], name: &str, index: Option<usize>) -> Option<&'a str> {
    if let Some((_, value)) = args.iter().find(|(key, _)| *key == name) {
        return Some(value);
    }
    index.and_then(|i| args.get(i)).map(|(_, value)| value.as_str())
}

/// Traduce y sustituye marcadores con nombre. Uso:
/// `trf!("Hola {nombre}", nombre = nombre)`.
#[macro_export]
macro_rules! trf {
    ($template:literal $(, $name:ident = $value:expr)* $(,)?) => {{
        $crate::i18n::format_named(
            $template,
            &[ $( (stringify!($name), format!("{}", $value)) ),* ],
        )
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_espanol_devuelve_el_texto_original() {
        set_language(Language::Es);
        assert_eq!(tr("Preferencias"), "Preferencias");
        assert_eq!(
            format_named("Hola {nombre}", &[("nombre", "Iván".into())]),
            "Hola Iván"
        );
    }

    #[test]
    fn los_idiomas_tienen_codigo_y_nombre() {
        assert_eq!(Language::Es.code(), "es");
        assert_eq!(Language::En.native_name(), "English");
        assert_eq!(Language::Fr.native_name(), "Français");
        assert_eq!(Language::Pt.native_name(), "Português");
    }

    #[test]
    fn el_formateo_con_posicionales_funciona() {
        set_language(Language::Es);
        assert_eq!(
            format_named(
                "{0} y {}",
                &[("_0", "A".into()), ("_1", "B".into())]
            ),
            "A y B"
        );
        assert_eq!(
            format_named("{{literal}} {}", &[("_0", "X".into())]),
            "{literal} X"
        );
    }
}
