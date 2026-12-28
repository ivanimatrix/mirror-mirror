use super::*;

/// Acciones del administrador de sesiones.
pub(crate) enum SessionManagerAct {
    Edit(usize),
    Load(usize),
}

/// Etiqueta humana del último uso de un sitio.
pub(crate) fn site_used_label(last: &Option<String>) -> String {
    let Some(raw) = last.as_deref() else {
        return crate::i18n::tr("Sin usar todavía").to_string();
    };
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    if raw.starts_with(&today) {
        let hm = raw.split_whitespace().nth(1).unwrap_or("");
        crate::trf!("Usado hoy, {hm}", hm = hm)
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
            crate::trf!("Usado el {date}", date = date)
        } else {
            crate::trf!("Usado el {short}", short = short)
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

/// ¿El perfil guardado apunta a un servidor remoto?
pub(crate) fn profile_is_remote(p: &Profile) -> bool {
    matches!(p.kind.as_str(), "sftp" | "ftp")
}

/// Etiqueta legible del tipo de origen de una sesión.
pub(crate) fn profile_kind_label(p: &Profile) -> String {
    match p.kind.as_str() {
        "local" | "" => crate::i18n::tr("Local").to_string(),
        "sftp" => crate::i18n::tr("Remoto · SFTP").to_string(),
        "ftp" if p.secure => crate::i18n::tr("Remoto · FTPS").to_string(),
        "ftp" => crate::i18n::tr("Remoto · FTP").to_string(),
        other => crate::trf!("Remoto · {}", _0 = other.to_uppercase()),
    }
}

/// Ruta visible de un lado de la sesión (carpeta local o carpeta remota).
pub(crate) fn profile_path_label(p: &Profile) -> String {
    if profile_is_remote(p) {
        if p.remote_path.trim().is_empty() {
            "/".to_string()
        } else {
            p.remote_path.clone()
        }
    } else {
        p.path.clone()
    }
}

/// Nombre legible del método de autenticación guardado.
pub(crate) fn profile_auth_label(auth: &str) -> &'static str {
    match auth {
        "key" => crate::i18n::tr("Clave privada"),
        "agent" => crate::i18n::tr("Agente SSH"),
        _ => crate::i18n::tr("Contraseña"),
    }
}

/// ¿La sesión coincide con el texto de búsqueda?
pub(crate) fn session_matches_query(s: &Session, q: &str) -> bool {
    q.is_empty()
        || s.name.to_lowercase().contains(q)
        || profile_path_label(&s.left).to_lowercase().contains(q)
        || profile_path_label(&s.right).to_lowercase().contains(q)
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
