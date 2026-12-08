use super::*;

/// Acciones del administrador de sesiones.
pub(crate) enum SessionManagerAct {
    Add,
    Edit(usize),
    Delete(usize),
    Load(usize),
}

/// Etiqueta humana del último uso de un sitio.
pub(crate) fn site_used_label(last: &Option<String>) -> String {
    let Some(raw) = last.as_deref() else {
        return "Sin usar todavía".to_string();
    };
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    if raw.starts_with(&today) {
        let hm = raw.split_whitespace().nth(1).unwrap_or("");
        format!("Usado hoy, {hm}")
    } else {
        let date = raw.split_whitespace().next().unwrap_or(raw);
        let short: String = date
            .split('-')
            .rev()
            .take(2)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join("/");
        if short.is_empty() {
            format!("Usado el {date}")
        } else {
            format!("Usado el {short}")
        }
    }
}

/// Nombre corto del protocolo guardado.
pub(crate) fn proto_name(kind: &str) -> &'static str {
    match kind {
        "ftp" => "FTP",
        "sftp" => "SFTP",
        _ => "LOCAL",
    }
}

/// Color sobrio por protocolo.
pub(crate) fn proto_color(kind: &str, dark: bool) -> Color32 {
    match kind {
        "ftp" => {
            if dark {
                Color32::from_rgb(206, 160, 90)
            } else {
                Color32::from_rgb(146, 96, 26)
            }
        }
        _ => {
            if dark {
                Color32::from_rgb(130, 160, 205)
            } else {
                Color32::from_rgb(47, 101, 160)
            }
        }
    }
}

/// ¿Existe el archivo de clave privada? (expande `~/`).
pub(crate) fn key_file_exists(p: &str) -> bool {
    let path = if let Some(rest) = p.trim().strip_prefix("~/") {
        match std::env::var_os("HOME") {
            Some(h) => std::path::PathBuf::from(h).join(rest),
            None => std::path::PathBuf::from(p.trim()),
        }
    } else {
        std::path::PathBuf::from(p.trim())
    };
    path.is_file()
}
