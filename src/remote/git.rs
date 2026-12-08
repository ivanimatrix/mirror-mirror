use super::*;
// ───────────────────────────── Rama de git (solo lectura) ─────────────────────────────

pub(crate) struct GitFs {
    repo: Repository,
    tree: Oid,
    time: Option<SystemTime>,
}

pub(crate) fn connect_git(dir: &Path, branch: &str) -> Result<GitFs, String> {
    let repo = Repository::discover(dir).map_err(|e| format!("git: {e}"))?;
    let wd = repo
        .workdir()
        .ok_or("El repositorio no tiene carpeta de trabajo")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let base = dir.canonicalize().map_err(|e| e.to_string())?;
    let sub = base
        .strip_prefix(&wd)
        .map(|p| p.to_path_buf())
        .unwrap_or_default();

    let (tree, time) = {
        let b = repo
            .find_branch(branch, BranchType::Local)
            .map_err(|e| format!("Rama «{branch}»: {e}"))?;
        let commit = b.get().peel_to_commit().map_err(|e| e.to_string())?;
        let time = UNIX_EPOCH + Duration::from_secs(commit.time().seconds().max(0) as u64);
        let root = commit.tree().map_err(|e| e.to_string())?;
        let id = if sub.as_os_str().is_empty() {
            root.id()
        } else {
            root.get_path(&sub)
                .map_err(|_| format!("La carpeta no existe en la rama «{branch}»"))?
                .id()
        };
        (id, time)
    };
    Ok(GitFs {
        repo,
        tree,
        time: Some(time),
    })
}

impl Fs for GitFs {
    fn list(&mut self, cancel: &AtomicBool) -> Result<Listing, String> {
        let tree = self.repo.find_tree(self.tree).map_err(|e| e.to_string())?;
        let mut out = Listing::new();
        let (repo, time) = (&self.repo, self.time);
        let _ = tree.walk(TreeWalkMode::PreOrder, |root, entry| {
            if cancelled(cancel) {
                return TreeWalkResult::Abort;
            }
            let Some(name) = entry.name() else {
                return TreeWalkResult::Ok;
            };
            let rel = PathBuf::from(root).join(name);
            match entry.kind() {
                Some(ObjectType::Tree) => {
                    let mode = Some((entry.filemode() as u32) & 0o777);
                    out.insert(
                        rel,
                        (
                            true,
                            Meta {
                                size: 0,
                                modified: time,
                                mode,
                            },
                        ),
                    );
                }
                Some(ObjectType::Blob) => {
                    let size = repo
                        .find_blob(entry.id())
                        .map(|b| b.size() as u64)
                        .unwrap_or(0);
                    let mode = Some((entry.filemode() as u32) & 0o777);
                    out.insert(
                        rel,
                        (
                            false,
                            Meta {
                                size,
                                modified: time,
                                mode,
                            },
                        ),
                    );
                }
                _ => {}
            }
            TreeWalkResult::Ok
        });
        if cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        Ok(out)
    }

    fn list_dir(&mut self, rel: &Path, cancel: &AtomicBool) -> Result<Vec<(String, bool)>, String> {
        if cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        let root = self.repo.find_tree(self.tree).map_err(|e| e.to_string())?;
        let tree = if rel.as_os_str().is_empty() {
            root
        } else {
            let entry = root.get_path(rel).map_err(|e| e.to_string())?;
            self.repo.find_tree(entry.id()).map_err(|e| e.to_string())?
        };
        let mut out = Vec::new();
        for entry in tree.iter() {
            let Some(name) = entry.name() else { continue };
            if name == ".git" {
                continue;
            }
            out.push((name.to_string(), entry.kind() == Some(ObjectType::Tree)));
        }
        sort_rows(&mut out);
        Ok(out)
    }

    fn list_children(
        &mut self,
        rel: &Path,
        cancel: &AtomicBool,
    ) -> Result<Vec<(PathBuf, bool, Meta)>, String> {
        if cancelled(cancel) {
            return Err(CANCELLED.into());
        }
        let root = self.repo.find_tree(self.tree).map_err(|e| e.to_string())?;
        let tree = if rel.as_os_str().is_empty() {
            root
        } else {
            let entry = root.get_path(rel).map_err(|e| e.to_string())?;
            self.repo.find_tree(entry.id()).map_err(|e| e.to_string())?
        };
        let mut out = Vec::new();
        for entry in tree.iter() {
            if cancelled(cancel) {
                return Err(CANCELLED.into());
            }
            let Some(name) = entry.name() else { continue };
            if name == ".git" {
                continue;
            }
            let is_dir = entry.kind() == Some(ObjectType::Tree);
            let size = if is_dir {
                0
            } else {
                self.repo
                    .find_blob(entry.id())
                    .map(|b| b.size() as u64)
                    .unwrap_or(0)
            };
            let mode = Some((entry.filemode() as u32) & 0o777);
            out.push((
                rel.join(name),
                is_dir,
                Meta {
                    size,
                    modified: self.time,
                    mode,
                },
            ));
        }
        sort_children(&mut out);
        Ok(out)
    }

    fn real_dir(&mut self, rel: &Path) -> Result<String, String> {
        Ok(rel.to_string_lossy().replace('\\', "/"))
    }

    fn read(&mut self, rel: &Path, max: u64) -> Result<Vec<u8>, String> {
        let tree = self.repo.find_tree(self.tree).map_err(|e| e.to_string())?;
        let entry = tree.get_path(rel).map_err(|e| e.to_string())?;
        let blob = self.repo.find_blob(entry.id()).map_err(|e| e.to_string())?;
        if blob.size() as u64 > max {
            return Err(too_big(max));
        }
        Ok(blob.content().to_vec())
    }

    fn mkdir_all(&mut self, _rel: &Path) -> Result<(), String> {
        Err(READ_ONLY.into())
    }

    fn write(
        &mut self,
        _rel: &Path,
        _data: &[u8],
        _mtime: Option<SystemTime>,
    ) -> Result<(), String> {
        Err(READ_ONLY.into())
    }

    fn remove_file(&mut self, _rel: &Path) -> Result<(), String> {
        Err(READ_ONLY.into())
    }

    fn remove_dir(&mut self, _rel: &Path) -> Result<(), String> {
        Err(READ_ONLY.into())
    }

    fn rename(&mut self, _from: &Path, _to: &Path) -> Result<(), String> {
        Err(READ_ONLY.into())
    }

    fn stat(&mut self, rel: &Path) -> FileStat {
        let mode = self
            .repo
            .find_tree(self.tree)
            .ok()
            .and_then(|t| t.get_path(rel).ok().map(|e| (e.filemode() as u32) & 0o777));
        FileStat {
            size: 0,
            modified: self.time,
            mode,
        }
    }

    fn is_remote(&self) -> bool {
        false
    }

    fn has_real_mtime(&self) -> bool {
        false
    }
}

