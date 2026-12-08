use super::*;
fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        if let Some(windows) = std::env::var_os("WINDIR")
            .or_else(|| std::env::var_os("SystemRoot"))
            .filter(|value| !value.is_empty())
        {
            dirs.push(PathBuf::from(windows).join("Fonts"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|value| !value.is_empty()) {
            dirs.push(
                PathBuf::from(local)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Fonts"),
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/System/Library/Fonts"));
        dirs.push(PathBuf::from("/Library/Fonts"));
        if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
            dirs.push(PathBuf::from(home).join("Library").join("Fonts"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|value| !value.is_empty()) {
            dirs.push(PathBuf::from(&home).join(".fonts"));
            dirs.push(
                PathBuf::from(&home)
                    .join(".local")
                    .join("share")
                    .join("fonts"),
            );
        }
        dirs.push(PathBuf::from("/usr/share/fonts"));
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
    }
    dirs
}

fn face_is_monospace(face: &ttf_parser::Face<'_>) -> bool {
    let Some(reference) = face.glyph_index('M') else {
        return false;
    };
    let Some(width) = face.glyph_hor_advance(reference) else {
        return false;
    };
    ['i', 'W', '0', ' ', 'm', '.'].iter().all(|character| {
        face.glyph_index(*character)
            .and_then(|glyph| face.glyph_hor_advance(glyph))
            == Some(width)
    })
}

pub(crate) fn detect_system_fonts() -> Vec<SystemFont> {
    let mut fonts = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut dirs = font_dirs();
    dirs.retain(|dir| dir.is_dir());

    for dir in dirs {
        for entry in WalkDir::new(dir)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
        {
            if fonts.len() >= 500 {
                break;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .map(|value| value.to_ascii_lowercase());
            if !matches!(extension.as_deref(), Some("ttf" | "otf" | "ttc" | "otc")) {
                continue;
            }
            let Ok(metadata) = fs::metadata(path) else {
                continue;
            };
            if metadata.len() > 64 * 1024 * 1024 {
                continue;
            }
            let Ok(data) = fs::read(path) else {
                continue;
            };
            let faces = if matches!(extension.as_deref(), Some("ttc" | "otc")) {
                ttf_parser::fonts_in_collection(&data).unwrap_or(1).min(64)
            } else {
                1
            };
            for index in 0..faces {
                let Ok(face) = ttf_parser::Face::parse(&data, index) else {
                    continue;
                };
                let family = face
                    .names()
                    .into_iter()
                    .find(|name| name.name_id == ttf_parser::name_id::FAMILY)
                    .and_then(|name| name.to_string());
                let subfamily = face
                    .names()
                    .into_iter()
                    .find(|name| name.name_id == ttf_parser::name_id::SUBFAMILY)
                    .and_then(|name| name.to_string());
                let Some(family) = family.or_else(|| {
                    path.file_stem()
                        .and_then(|stem| stem.to_str())
                        .map(str::to_string)
                }) else {
                    continue;
                };
                let name = match subfamily.as_deref() {
                    Some(subfamily)
                        if !subfamily.is_empty()
                            && !matches!(
                                subfamily.to_ascii_lowercase().as_str(),
                                "regular" | "book" | "normal"
                            ) =>
                    {
                        format!("{family} ({subfamily})")
                    }
                    _ => family,
                };
                let key = format!("{}|{}|{}", name.to_lowercase(), path.display(), index);
                if seen.insert(key) {
                    fonts.push(SystemFont {
                        name,
                        path: path.to_path_buf(),
                        index,
                        monospace: face_is_monospace(&face),
                    });
                }
            }
        }
    }

    fonts.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    fonts
}
