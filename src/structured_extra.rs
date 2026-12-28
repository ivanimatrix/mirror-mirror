//! Comparadores estructurales adicionales: XML, HTML, INI, properties,
//! Markdown y SQL.
//!
//! Cada normalizador convierte el documento en una forma canónica estable y
//! conserva el orden cuando es significativo. Los documentos inválidos
//! devuelven un error en lugar de ocultar el problema.

fn collapse_whitespace(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ───────────────────────────── XML / HTML ─────────────────────────────

pub(crate) enum MarkupToken {
    Start {
        name: String,
        attributes: Vec<(String, String)>,
        self_closing: bool,
    },
    End {
        name: String,
    },
    Text(String),
}

/// Normaliza XML conservando el orden y la jerarquía.
pub fn normalize_xml(text: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut stack: Vec<String> = Vec::new();
    for token in markup_tokens(text, false)? {
        match token {
            MarkupToken::Start {
                name,
                attributes,
                self_closing,
            } => {
                let attrs = attributes
                    .iter()
                    .map(|(key, value)| format!(" {key}={value}"))
                    .collect::<String>();
                out.push_str(&format!("<{name}{attrs}>\n"));
                if !self_closing {
                    stack.push(name);
                }
            }
            MarkupToken::End { name } => {
                let Some(open) = stack.pop() else {
                    return Err(crate::trf!("XML inválido: cierre </{name}> sin apertura", name = name));
                };
                if open != name {
                    return Err(crate::trf!(
                        "XML inválido: se cierra </{name}> pero está abierto <{open}>",
                        name = name,
                        open = open
                    ));
                }
                out.push_str(&format!("</{name}>\n"));
            }
            MarkupToken::Text(value) => {
                // En XML el espacio interno del texto puede ser significativo:
                // solo se recorta el espacio de formateo de los extremos.
                let value = value.trim();
                if !value.is_empty() {
                    out.push_str(&format!("#text: {value}\n"));
                }
            }
        }
    }
    if let Some(open) = stack.pop() {
        return Err(crate::trf!("XML inválido: falta cerrar <{open}>", open = open));
    }
    Ok(out)
}

/// Normaliza HTML de forma tolerante.
pub fn normalize_html(text: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut saw_tag = false;
    for token in markup_tokens(text, true)? {
        match token {
            MarkupToken::Start {
                name,
                attributes,
                self_closing,
            } => {
                let mut attrs = attributes
                    .iter()
                    .map(|(key, value)| format!(" {key}={value}"))
                    .collect::<String>();
                if self_closing {
                    attrs.push('/');
                }
                out.push_str(&format!("<{name}{attrs}>\n"));
                saw_tag = true;
            }
            MarkupToken::End { name } => {
                out.push_str(&format!("</{name}>\n"));
                saw_tag = true;
            }
            MarkupToken::Text(value) => {
                let value = collapse_whitespace(&value);
                if !value.is_empty() {
                    out.push_str(&format!("#text: {value}\n"));
                }
            }
        }
    }
    if !saw_tag {
        return Err(crate::i18n::tr("el documento no contiene etiquetas").into());
    }
    Ok(out)
}

pub(crate) fn markup_tokens(text: &str, html: bool) -> Result<Vec<MarkupToken>, String> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0usize;
    let mut text_start = 0usize;
    while index < bytes.len() {
        if bytes[index] != b'<' {
            index += 1;
            continue;
        }
        if text_start < index {
            let value = &text[text_start..index];
            if !value.trim().is_empty() {
                tokens.push(MarkupToken::Text(value.to_string()));
            }
        }
        if text[index..].starts_with("<!--") {
            let Some(end) = text[index + 4..].find("-->") else {
                return Err(crate::i18n::tr("comentario XML/HTML sin cerrar").into());
            };
            index += 4 + end + 3;
            text_start = index;
            continue;
        }
        if text[index..].starts_with("<![CDATA[") {
            let Some(end) = text[index + 9..].find("]]>") else {
                return Err(crate::i18n::tr("CDATA sin cerrar").into());
            };
            tokens.push(MarkupToken::Text(
                text[index + 9..index + 9 + end].to_string(),
            ));
            index += 9 + end + 3;
            text_start = index;
            continue;
        }
        if text[index..].starts_with("<!") || text[index..].starts_with("<?") {
            let Some(end) = text[index..].find('>') else {
                return Err(crate::i18n::tr("declaración XML/HTML sin cerrar").into());
            };
            index += end + 1;
            text_start = index;
            continue;
        }
        let Some(end) = find_tag_end(text, index + 1) else {
            return Err(crate::i18n::tr("etiqueta XML/HTML sin cerrar").into());
        };
        let inner = text[index + 1..end].trim();
        let closing = inner.starts_with('/');
        let self_closing = inner.ends_with('/') && !closing;
        let body = inner.trim_start_matches('/').trim_end_matches('/').trim();
        let name_end = body
            .char_indices()
            .find(|(_, character)| character.is_whitespace())
            .map(|(position, _)| position)
            .unwrap_or(body.len());
        let mut name = body[..name_end].to_string();
        if html {
            name = name.to_ascii_lowercase();
        }
        if name.is_empty() {
            return Err(crate::i18n::tr("etiqueta vacía").into());
        }
        if closing {
            tokens.push(MarkupToken::End { name });
            index = end + 1;
            text_start = index;
            continue;
        }
        let attributes = parse_attributes(&body[name_end..], html)?;
        let void = html && is_void_html(&name);
        tokens.push(MarkupToken::Start {
            name,
            attributes,
            self_closing: self_closing || void,
        });
        index = end + 1;
        text_start = index;
    }
    if text_start < bytes.len() {
        let value = &text[text_start..];
        if !value.trim().is_empty() {
            tokens.push(MarkupToken::Text(value.to_string()));
        }
    }
    Ok(tokens)
}

fn find_tag_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = start;
    let mut quote = None;
    while index < bytes.len() {
        match bytes[index] {
            b'\'' | b'"' if quote.is_none() => quote = Some(bytes[index]),
            byte if Some(byte) == quote => quote = None,
            b'>' if quote.is_none() => return Some(index),
            _ => {}
        }
        index += 1;
    }
    None
}

fn parse_attributes(text: &str, html: bool) -> Result<Vec<(String, String)>, String> {
    let mut attributes = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let name_start = index;
        while index < bytes.len() && !bytes[index].is_ascii_whitespace() && bytes[index] != b'=' {
            index += 1;
        }
        let mut name = text[name_start..index].to_string();
        if html {
            name = name.to_ascii_lowercase();
        }
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let value = if index < bytes.len() && bytes[index] == b'=' {
            index += 1;
            while index < bytes.len() && bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            let quote = bytes.get(index).copied();
            if matches!(quote, Some(b'\'') | Some(b'"')) {
                let quote = quote.unwrap();
                index += 1;
                let start = index;
                while index < bytes.len() && bytes[index] != quote {
                    index += 1;
                }
                if index >= bytes.len() {
                    return Err(crate::i18n::tr("atributo sin comilla de cierre").into());
                }
                let value = text[start..index].to_string();
                index += 1;
                value
            } else {
                let start = index;
                while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
                    index += 1;
                }
                text[start..index].to_string()
            }
        } else if html {
            String::new()
        } else {
            return Err(crate::trf!("atributo XML sin valor: {name}", name = name));
        };
        attributes.push((name, format!("\"{}\"", value.replace('"', "&quot;"))));
    }
    attributes.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(attributes)
}

fn is_void_html(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

// ───────────────────────────── INI / Properties ─────────────────────────────

/// Normaliza INI: secciones y claves ordenadas, duplicados conservados.
pub fn normalize_ini(text: &str) -> Result<String, String> {
    let mut sections: Vec<(String, Vec<(String, String)>)> = vec![(String::new(), Vec::new())];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            let Some(end) = line.find(']') else {
                return Err(crate::trf!("sección INI sin cerrar: {line}", line = line));
            };
            sections.push((line[1..end].trim().to_string(), Vec::new()));
            continue;
        }
        let Some(separator) = line.find(['=', ':']) else {
            return Err(crate::trf!("línea INI inválida: {line}", line = line));
        };
        let key = line[..separator].trim().to_string();
        if key.is_empty() {
            return Err(crate::trf!("clave INI vacía: {line}", line = line));
        }
        sections
            .last_mut()
            .expect("siempre hay sección")
            .1
            .push((key, line[separator + 1..].trim().to_string()));
    }
    sections.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = String::new();
    for (section, entries) in &mut sections {
        if !section.is_empty() {
            out.push_str(&format!("[{section}]\n"));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (key, value) in entries {
            out.push_str(&format!("{key}={value}\n"));
        }
    }
    Ok(out)
}

/// Normaliza `.properties` con continuaciones resueltas.
pub fn normalize_properties(text: &str) -> Result<String, String> {
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut pending = String::new();
    for line in text.lines() {
        let line = line.trim_end();
        if pending.is_empty()
            && (line.trim().is_empty() || line.trim_start().starts_with(['#', '!']))
        {
            continue;
        }
        let line = if pending.is_empty() {
            line
        } else {
            line.trim_start()
        };
        let continues = line.ends_with('\\');
        pending.push_str(if continues {
            line.trim_end_matches('\\')
        } else {
            line
        });
        if continues {
            continue;
        }
        let line = std::mem::take(&mut pending);
        let line = line.trim_start();
        let Some(separator) = line.find(['=', ':']) else {
            return Err(crate::trf!("propiedad sin separador: {line}", line = line));
        };
        let key = unescape_properties(line[..separator].trim());
        if key.is_empty() {
            return Err(crate::i18n::tr("propiedad con clave vacía").into());
        }
        entries.push((key, unescape_properties(line[separator + 1..].trim_start())));
    }
    if !pending.is_empty() {
        return Err(crate::i18n::tr("propiedad con continuación sin terminar").into());
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries
        .into_iter()
        .map(|(key, value)| format!("{key}={value}\n"))
        .collect())
}

fn unescape_properties(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(character) = chars.next() {
        if character == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(character);
        }
    }
    out
}

// ───────────────────────────── Markdown ─────────────────────────────

/// Normaliza la estructura Markdown conservando el contenido de los bloques
/// de código y el orden de los elementos.
pub fn normalize_markdown(text: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut paragraph = String::new();
    let mut lists: Vec<(usize, String)> = Vec::new();
    let mut in_code: Option<(String, String)> = None;

    fn flush_paragraph(out: &mut String, paragraph: &mut String) {
        let value = collapse_whitespace(paragraph);
        if !value.is_empty() {
            out.push_str(&format!("P: {value}\n"));
            paragraph.clear();
        }
    }
    fn flush_lists(out: &mut String, lists: &mut Vec<(usize, String)>) {
        for (level, item) in lists.drain(..) {
            out.push_str(&format!("LI{level}: {item}\n"));
        }
    }

    for line in text.lines() {
        let trimmed = line.trim_end();
        if let Some((fence, language)) = &in_code {
            if trimmed.trim_start().starts_with(fence) {
                out.push_str(&format!("CODE[{language}]:\n"));
                in_code = None;
            } else {
                out.push_str(&format!("  {line}\n"));
            }
            continue;
        }
        let stripped = trimmed.trim_start();
        if stripped.starts_with("```") || stripped.starts_with("~~~") {
            flush_lists(&mut out, &mut lists);
            flush_paragraph(&mut out, &mut paragraph);
            let fence = if stripped.starts_with("```") {
                "```"
            } else {
                "~~~"
            };
            in_code = Some((
                fence.to_string(),
                stripped[fence.len()..].trim().to_string(),
            ));
            continue;
        }
        if stripped.is_empty() {
            flush_lists(&mut out, &mut lists);
            flush_paragraph(&mut out, &mut paragraph);
            continue;
        }
        if let Some(heading) = parse_heading(stripped) {
            flush_lists(&mut out, &mut lists);
            flush_paragraph(&mut out, &mut paragraph);
            out.push_str(&heading);
            out.push('\n');
            continue;
        }
        if let Some((level, item)) = parse_list_item(stripped) {
            flush_paragraph(&mut out, &mut paragraph);
            lists.push((level, item));
            continue;
        }
        if stripped.starts_with('>') {
            flush_lists(&mut out, &mut lists);
            flush_paragraph(&mut out, &mut paragraph);
            let level = stripped.chars().take_while(|c| *c == '>').count();
            out.push_str(&format!(
                "Q{level}: {}\n",
                collapse_whitespace(stripped[level..].trim_start())
            ));
            continue;
        }
        if !lists.is_empty() {
            flush_lists(&mut out, &mut lists);
        }
        if !paragraph.is_empty() {
            paragraph.push(' ');
        }
        paragraph.push_str(stripped);
    }
    if in_code.is_some() {
        return Err(crate::i18n::tr("bloque de código Markdown sin cerrar").into());
    }
    flush_lists(&mut out, &mut lists);
    flush_paragraph(&mut out, &mut paragraph);
    Ok(out)
}

fn parse_heading(line: &str) -> Option<String> {
    let hashes = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    let rest = line[hashes..].strip_prefix(' ')?;
    Some(format!(
        "H{hashes}: {}",
        collapse_whitespace(rest.trim().trim_end_matches('#'))
    ))
}

fn parse_list_item(line: &str) -> Option<(usize, String)> {
    let indent = line
        .chars()
        .take_while(|character| character.is_whitespace())
        .count();
    let rest = &line[indent..];
    let marker_len = if rest.starts_with("- ") || rest.starts_with("* ") || rest.starts_with("+ ") {
        2
    } else {
        let digits = rest
            .chars()
            .take_while(|character| character.is_ascii_digit())
            .count();
        if digits > 0 && rest[digits..].starts_with(". ") {
            digits + 2
        } else {
            return None;
        }
    };
    Some((indent / 2, collapse_whitespace(&rest[marker_len..])))
}

// ───────────────────────────── SQL ─────────────────────────────

/// Normaliza SQL: comentarios fuera, espacios colapsados, palabras clave en
/// mayúsculas y literales/identificadores intactos.
pub fn normalize_sql_structure(text: &str) -> Result<String, String> {
    let mut out = String::new();
    let bytes = text.as_bytes();
    let mut index = 0usize;
    let mut pending_space = false;
    let mut emitted = false;
    while index < bytes.len() {
        if bytes[index].is_ascii_whitespace() {
            pending_space = true;
            index += 1;
            continue;
        }
        if bytes[index] == b'-' && bytes.get(index + 1) == Some(&b'-') {
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            pending_space = true;
            continue;
        }
        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'*') {
            index += 2;
            while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/') {
                index += 1;
            }
            index = (index + 2).min(bytes.len());
            pending_space = true;
            continue;
        }
        if pending_space && emitted {
            out.push(' ');
        }
        pending_space = false;
        let byte = bytes[index];
        match byte {
            b'\'' | b'"' | b'`' => {
                let quote = byte;
                let start = index;
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == b'\\' && quote != b'`' {
                        index = (index + 2).min(bytes.len());
                        continue;
                    }
                    if bytes[index] == quote {
                        if index + 1 < bytes.len() && bytes[index + 1] == quote {
                            index += 2;
                            continue;
                        }
                        index += 1;
                        break;
                    }
                    index += 1;
                }
                out.push_str(&text[start..index]);
                emitted = true;
            }
            b'[' => {
                let start = index;
                index += 1;
                while index < bytes.len() && bytes[index] != b']' {
                    index += 1;
                }
                index = (index + 1).min(bytes.len());
                out.push_str(&text[start..index]);
                emitted = true;
            }
            b'$' => {
                if let Some(tag) = sql_dollar_tag(&text[index..]) {
                    let start = index;
                    let mut cursor = index + tag.len();
                    while cursor + tag.len() <= bytes.len() {
                        if &bytes[cursor..cursor + tag.len()] == tag.as_bytes() {
                            cursor += tag.len();
                            break;
                        }
                        cursor += 1;
                    }
                    index = cursor;
                    out.push_str(&text[start..index]);
                    emitted = true;
                } else {
                    out.push('$');
                    index += 1;
                    emitted = true;
                }
            }
            b';' => {
                while out.ends_with(' ') {
                    out.pop();
                }
                out.push_str(";\n");
                index += 1;
                emitted = false;
            }
            byte if byte.is_ascii_alphanumeric() || byte == b'_' => {
                let start = index;
                while index < bytes.len()
                    && (bytes[index].is_ascii_alphanumeric()
                        || bytes[index] == b'_'
                        || bytes[index] == b'$')
                {
                    index += 1;
                }
                let word = &text[start..index];
                if SQL_KEYWORDS
                    .iter()
                    .any(|keyword| word.eq_ignore_ascii_case(keyword))
                {
                    out.push_str(&word.to_ascii_uppercase());
                } else {
                    out.push_str(word);
                }
                emitted = true;
            }
            b'!' if bytes.get(index + 1) == Some(&b'=') => {
                out.push_str("<>");
                index += 2;
                emitted = true;
            }
            _ => {
                out.push(byte as char);
                index += 1;
                emitted = true;
            }
        }
    }
    if !out.trim().is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if out.trim().is_empty() {
        return Err(crate::i18n::tr("el archivo SQL está vacío o solo tiene comentarios").into());
    }
    Ok(out)
}

fn sql_dollar_tag(text: &str) -> Option<String> {
    if !text.starts_with('$') {
        return None;
    }
    let end = text[1..].find('$')? + 1;
    let tag = &text[..=end];
    if tag[1..end]
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '_')
    {
        Some(tag.to_string())
    } else {
        None
    }
}

const SQL_KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "JOIN",
    "INNER",
    "LEFT",
    "RIGHT",
    "FULL",
    "OUTER",
    "CROSS",
    "ON",
    "USING",
    "INSERT",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "ALTER",
    "DROP",
    "TABLE",
    "VIEW",
    "INDEX",
    "UNIQUE",
    "PRIMARY",
    "KEY",
    "FOREIGN",
    "REFERENCES",
    "CHECK",
    "DEFAULT",
    "NOT",
    "NULL",
    "AND",
    "OR",
    "IN",
    "IS",
    "LIKE",
    "BETWEEN",
    "EXISTS",
    "GROUP",
    "BY",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "UNION",
    "ALL",
    "DISTINCT",
    "AS",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "TRANSACTION",
    "ADD",
    "COLUMN",
    "CONSTRAINT",
    "CASCADE",
    "RESTRICT",
    "GRANT",
    "REVOKE",
    "WITH",
];
