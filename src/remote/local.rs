use super::*;
// ───────────────────────────── Local ─────────────────────────────

pub(crate) struct LocalFs {
    pub(crate) root: PathBuf,
}

impl Fs for LocalFs {
    fn list(&mut self, cancel: &AtomicBool) -> Result<Listing, String> {
        fs::read_dir(&self.root).map_err(|e| format!("{}: {e}", self.root.display()))?;
        let mut map = Listing::new();
        let it = WalkDir::new(&self.root)
            .min_depth(1)
            .into_iter()
            .filter_entry(|e| e.file_name() != std::ffi::OsStr::new(".git"));
        for e in it.flatten() {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let Ok(rel) = e.path().strip_prefix(&self.root) else {
                continue;
            };
            let Ok(md) = e.metadata() else { continue };
            map.insert(
                rel.to_path_buf(),
                (
                    md.is_dir(),
                    Meta {
                        size: md.len(),
                        modified: md.modified().ok(),
                        mode: mode_of(&md),
                    },
                ),
            );
        }
        Ok(map)
    }

    fn list_dir(&mut self, rel: &Path, cancel: &AtomicBool) -> Result<Vec<(String, bool)>, String> {
        let dir = self.root.join(rel);
        let rd = fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut out = Vec::new();
        for entry in rd.flatten() {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name == ".git" {
                continue;
            }
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            out.push((name, is_dir));
        }
        sort_rows(&mut out);
        Ok(out)
    }

    fn list_children(
        &mut self,
        rel: &Path,
        cancel: &AtomicBool,
    ) -> Result<Vec<(PathBuf, bool, Meta)>, String> {
        let dir = self.root.join(rel);
        let rd = fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut out = Vec::new();
        for entry in rd.flatten() {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name == ".git" {
                continue;
            }
            let Ok(md) = entry.metadata() else { continue };
            out.push((
                rel.join(&name),
                md.is_dir(),
                Meta {
                    size: md.len(),
                    modified: md.modified().ok(),
                    mode: mode_of(&md),
                },
            ));
        }
        sort_children(&mut out);
        Ok(out)
    }

    fn real_dir(&mut self, rel: &Path) -> Result<String, String> {
        let p = self.root.join(rel);
        let abs = fs::canonicalize(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        Ok(abs.to_string_lossy().replace('\\', "/"))
    }

    fn read(&mut self, rel: &Path, max: u64) -> Result<Vec<u8>, String> {
        let p = self.root.join(rel);
        let md = fs::metadata(&p).map_err(|e| e.to_string())?;
        if md.len() > max {
            return Err(too_big(max));
        }
        fs::read(&p).map_err(|e| e.to_string())
    }

    fn local_path(&self, rel: &Path) -> Option<PathBuf> {
        Some(self.root.join(rel))
    }

    fn mkdir_all(&mut self, rel: &Path) -> Result<(), String> {
        fs::create_dir_all(self.root.join(rel)).map_err(|e| e.to_string())
    }

    fn write(&mut self, rel: &Path, data: &[u8], mtime: Option<SystemTime>) -> Result<(), String> {
        let p = self.root.join(rel);
        fs::write(&p, data).map_err(|e| format!("{}: {e}", p.display()))?;
        if let Some(t) = mtime {
            if let Ok(f) = fs::OpenOptions::new().write(true).open(&p) {
                let _ = f.set_modified(t);
            }
        }
        Ok(())
    }

    fn remove_file(&mut self, rel: &Path) -> Result<(), String> {
        let p = self.root.join(rel);
        fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display()))
    }

    fn remove_dir(&mut self, rel: &Path) -> Result<(), String> {
        let p = self.root.join(rel);
        fs::remove_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        let a = self.root.join(from);
        let b = self.root.join(to);
        fs::rename(&a, &b).map_err(|e| format!("{} → {}: {e}", a.display(), b.display()))
    }

    fn stat(&mut self, rel: &Path) -> FileStat {
        let Ok(md) = fs::metadata(self.root.join(rel)) else {
            return FileStat::default();
        };
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            Some(md.permissions().mode() & 0o7777)
        };
        #[cfg(not(unix))]
        let mode = None;
        FileStat {
            size: md.len(),
            modified: md.modified().ok(),
            mode,
        }
    }

    fn is_remote(&self) -> bool {
        false
    }
}

