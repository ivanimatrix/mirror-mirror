use super::*;
use git2::{IndexEntry, IndexTime, Signature};
// ───────────────────────────── Rama de git ─────────────────────────────

/// Cambios pendientes sobre una rama: `Some` escribe/actualiza un archivo y
/// `None` lo borra. Se aplican de golpe al llamar a `finish`, que crea un
/// commit; así una copia de varios archivos no deja commits intermedios.
type Changes = BTreeMap<PathBuf, Option<Vec<u8>>>;

pub(crate) struct GitFs {
    repo: Repository,
    /// Árbol de la carpeta comparada dentro del commit de la rama.
    tree: Oid,
    /// Árbol vacío, para cuando la carpeta aún no existe en la rama.
    empty_tree: Oid,
    /// Subcarpeta de la carpeta comparada dentro del repositorio.
    sub: PathBuf,
    branch: String,
    time: Option<SystemTime>,
    changes: Changes,
}

pub(crate) fn connect_git(dir: &Path, branch: &str) -> Result<GitFs, String> {
    let repo = Repository::discover(dir).map_err(|e| format!("git: {e}"))?;
    let wd = repo
        .workdir()
        .ok_or(crate::i18n::tr("El repositorio no tiene carpeta de trabajo"))?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let base = dir.canonicalize().map_err(|e| e.to_string())?;
    let sub = base
        .strip_prefix(&wd)
        .map(|p| p.to_path_buf())
        .unwrap_or_default();

    let empty_tree = repo
        .treebuilder(None)
        .and_then(|b| b.write())
        .map_err(|e| crate::trf!("git: no se pudo crear un árbol vacío: {e}", e = e))?;
    let (tree, time) = {
        let b = repo
            .find_branch(branch, BranchType::Local)
            .map_err(|e| crate::trf!("Rama «{branch}»: {e}", branch = branch, e = e))?;
        let commit = b.get().peel_to_commit().map_err(|e| e.to_string())?;
        let time = UNIX_EPOCH + Duration::from_secs(commit.time().seconds().max(0) as u64);
        let root = commit.tree().map_err(|e| e.to_string())?;
        let id = if sub.as_os_str().is_empty() {
            root.id()
        } else {
            match root.get_path(&sub) {
                Ok(e) if e.kind() == Some(ObjectType::Tree) => e.id(),
                // La carpeta todavía no existe en esta rama: se compara como
                // vacía y las copias la crearán.
                Err(_) => empty_tree,
                Ok(_) => {
                    return Err(crate::trf!(
                        "En la rama «{branch}» hay un archivo donde se esperaba la carpeta",
                        branch = branch
                    ))
                }
            }
        };
        (id, time)
    };
    Ok(GitFs {
        repo,
        tree,
        empty_tree,
        sub,
        branch: branch.to_string(),
        time: Some(time),
        changes: Changes::new(),
    })
}

/// Convierte una ruta relativa en la ruta que usa el índice de git (siempre
/// con `/`), rechazando rutas absolutas o que salgan de la carpeta.
fn git_rel(rel: &Path) -> Result<String, String> {
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            std::path::Component::Normal(p) => parts.push(p.to_string_lossy().to_string()),
            std::path::Component::CurDir => {}
            _ => return Err(crate::i18n::tr("Ruta no válida para una rama de git").into()),
        }
    }
    Ok(parts.join("/"))
}

fn entry(path: &str, mode: u32, len: usize) -> IndexEntry {
    IndexEntry {
        ctime: IndexTime::new(0, 0),
        mtime: IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode,
        uid: 0,
        gid: 0,
        file_size: len as u32,
        id: Oid::zero(),
        flags: 0,
        flags_extended: 0,
        path: path.as_bytes().to_vec(),
    }
}

fn worktree_dirty(repo: &Repository) -> bool {
    let mut opts = git2::StatusOptions::new();
    // Los archivos sin seguimiento no impiden actualizar la rama; si chocan
    // con una ruta nueva, el checkout seguro se detendrá sin sobrescribirlos.
    opts.include_untracked(false);
    repo.statuses(Some(&mut opts))
        .map(|s| !s.is_empty())
        .unwrap_or(true)
}

impl GitFs {
    fn full(&self, rel: &Path) -> Result<String, String> {
        let rel = git_rel(rel)?;
        let sub = git_rel(&self.sub)?;
        Ok(match (sub.is_empty(), rel.is_empty()) {
            (true, _) => rel,
            (_, true) => sub,
            _ => format!("{sub}/{rel}"),
        })
    }

    /// Archivos de la rama (no de los cambios pendientes) bajo `rel`.
    fn tree_files(&self, rel: &Path) -> Result<Vec<(PathBuf, Vec<u8>, u32)>, String> {
        let root = self.repo.find_tree(self.tree).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        if rel.as_os_str().is_empty() {
            for item in root.iter() {
                if item.kind() == Some(ObjectType::Blob) {
                    if let Some(name) = item.name() {
                        let blob = self.repo.find_blob(item.id()).map_err(|e| e.to_string())?;
                        out.push((
                            PathBuf::from(name),
                            blob.content().to_vec(),
                            item.filemode() as u32,
                        ));
                    }
                }
            }
            return Ok(out);
        }
        let item = root.get_path(rel).map_err(|e| e.to_string())?;
        if item.kind() == Some(ObjectType::Blob) {
            let blob = self.repo.find_blob(item.id()).map_err(|e| e.to_string())?;
            out.push((
                rel.to_path_buf(),
                blob.content().to_vec(),
                item.filemode() as u32,
            ));
            return Ok(out);
        }
        let subtree = self.repo.find_tree(item.id()).map_err(|e| e.to_string())?;
        let mut walk_err: Option<String> = None;
        subtree
            .walk(TreeWalkMode::PreOrder, |dir, child| {
                if child.kind() == Some(ObjectType::Blob) {
                    if let Some(name) = child.name() {
                        match self.repo.find_blob(child.id()) {
                            Ok(blob) => out.push((
                                rel.join(dir).join(name),
                                blob.content().to_vec(),
                                child.filemode() as u32,
                            )),
                            Err(e) => {
                                walk_err = Some(e.to_string());
                                return TreeWalkResult::Abort;
                            }
                        }
                    }
                }
                TreeWalkResult::Ok
            })
            .map_err(|e| e.to_string())?;
        if let Some(e) = walk_err {
            return Err(e);
        }
        Ok(out)
    }

    fn pending_files(&self, rel: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        self.changes
            .iter()
            .filter(|(p, _)| p.starts_with(rel))
            .map(|(p, d)| (p.clone(), d.clone()))
            .collect()
    }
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
        if let Some(change) = self.changes.get(rel) {
            return match change {
                Some(data) => {
                    if data.len() as u64 > max {
                        Err(too_big(max))
                    } else {
                        Ok(data.clone())
                    }
                }
                None => Err(crate::trf!("{} no existe en la rama", _0 = rel.display())),
            };
        }
        let tree = self.repo.find_tree(self.tree).map_err(|e| e.to_string())?;
        let entry = tree.get_path(rel).map_err(|e| e.to_string())?;
        let blob = self.repo.find_blob(entry.id()).map_err(|e| e.to_string())?;
        if blob.size() as u64 > max {
            return Err(too_big(max));
        }
        Ok(blob.content().to_vec())
    }

    fn mkdir_all(&mut self, rel: &Path) -> Result<(), String> {
        // Git no guarda carpetas vacías: basta con validar la ruta. Las
        // carpetas padre de cada archivo se crean solas en el árbol.
        let _ = self.full(rel)?;
        Ok(())
    }

    fn write(&mut self, rel: &Path, data: &[u8], _mtime: Option<SystemTime>) -> Result<(), String> {
        let _ = self.full(rel)?;
        self.changes.insert(rel.to_path_buf(), Some(data.to_vec()));
        Ok(())
    }

    fn remove_file(&mut self, rel: &Path) -> Result<(), String> {
        let _ = self.full(rel)?;
        self.changes.insert(rel.to_path_buf(), None);
        Ok(())
    }

    fn remove_dir(&mut self, rel: &Path) -> Result<(), String> {
        if rel.as_os_str().is_empty() {
            return Err(crate::i18n::tr("No se puede borrar la carpeta raíz de una rama").into());
        }
        let files = self.tree_files(rel)?;
        // Lo escrito en esta misma operación bajo la carpeta desaparece: se
        // quita del mapa en vez de marcarlo como borrado.
        let pending: Vec<PathBuf> = self
            .changes
            .keys()
            .filter(|p| p.starts_with(rel))
            .cloned()
            .collect();
        for p in pending {
            self.changes.remove(&p);
        }
        // Los archivos que ya estaban en la rama se marcan como borrados.
        for (path, _, _) in files {
            self.changes.insert(path, None);
        }
        Ok(())
    }

    fn rename(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        let _ = self.full(from)?;
        let _ = self.full(to)?;
        let mut files = self.tree_files(from)?;
        // Añade lo escrito antes en esta operación y descarta lo borrado.
        let pending = self.pending_files(from);
        for (path, data) in pending {
            files.retain(|(p, _, _)| p != &path);
            if let Some(data) = data {
                files.push((path, data, 0o100644));
            }
        }
        for (path, data, mode) in files {
            let suffix = path.strip_prefix(from).unwrap_or_else(|_| Path::new(""));
            let dest = to.join(suffix);
            self.changes.insert(path, None);
            self.changes.insert(dest, Some(data));
            let _ = mode;
        }
        Ok(())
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

    fn finish(&mut self, message: &str) -> Result<Option<String>, String> {
        if self.changes.is_empty() {
            return Ok(None);
        }
        let refname = format!("refs/heads/{}", self.branch);
        let parent = self
            .repo
            .find_reference(&refname)
            .and_then(|r| r.peel_to_commit())
            .map_err(|e| crate::trf!("Rama «{}»: {e}", _0 = self.branch, e = e))?;
        let parent_tree = parent.tree().map_err(|e| e.to_string())?;

        let head_is_branch = self
            .repo
            .head()
            .ok()
            .and_then(|h| h.shorthand().map(str::to_string))
            .as_deref()
            == Some(self.branch.as_str());
        if head_is_branch && worktree_dirty(&self.repo) {
            return Err(crate::trf!(
                "La rama «{}» es la carpeta de trabajo y tiene cambios sin confirmar. \
                 Confírmalos o guárdalos antes de aplicar cambios.",
                _0 = self.branch
            ));
        }

        // El índice debe pertenecer al repositorio para poder crear blobs. Se
        // trabaja en memoria: solo se escribe en disco al actualizar la rama
        // activa, y para entonces se habrá comprobado que no hay cambios.
        let mut index = self.repo.index().map_err(|e| e.to_string())?;
        index.clear().map_err(|e| e.to_string())?;
        index.read_tree(&parent_tree).map_err(|e| e.to_string())?;
        for (rel, change) in &self.changes {
            let full = self.full(rel)?;
            match change {
                Some(data) => {
                    let mode = index
                        .get_path(Path::new(&full), 0)
                        .map(|e| {
                            if e.mode & 0o111 != 0 {
                                0o100755
                            } else {
                                0o100644
                            }
                        })
                        .unwrap_or(0o100644);
                    index
                        .add_frombuffer(&entry(&full, mode, data.len()), data)
                        .map_err(|e| format!("{}: {e}", rel.display()))?;
                }
                None => {
                    let _ = index.remove_path(Path::new(&full));
                }
            }
        }
        let tree_id = index.write_tree_to(&self.repo).map_err(|e| e.to_string())?;
        if tree_id == parent_tree.id() {
            return Ok(None);
        }
        let tree = self.repo.find_tree(tree_id).map_err(|e| e.to_string())?;
        let sig = self
            .repo
            .signature()
            .or_else(|_| Signature::now("Mirror Mirror", "mirror@localhost"))
            .map_err(|e| e.to_string())?;
        let message = if message.trim().is_empty() {
            format!("Aplicar cambios en «{}»", self.branch)
        } else {
            message.trim().to_string()
        };

        // Si la rama es la carpeta de trabajo, se actualizan primero los
        // archivos (checkout seguro: ya se comprobó que no hay cambios) y
        // después se crea el commit. Así el índice queda coherente con HEAD.
        if head_is_branch {
            let obj = self
                .repo
                .find_object(tree_id, None)
                .map_err(|e| e.to_string())?;
            let mut cb = git2::build::CheckoutBuilder::new();
            cb.safe();
            self.repo
                .checkout_tree(&obj, Some(&mut cb))
                .map_err(|e| crate::trf!("No se pudo actualizar la carpeta de trabajo: {e}", e = e))?;
        }
        let oid = self
            .repo
            .commit(Some(&refname), &sig, &sig, &message, &tree, &[&parent])
            .map_err(|e| crate::trf!("No se pudo crear el commit: {e}", e = e))?;
        self.tree = if self.sub.as_os_str().is_empty() {
            tree_id
        } else {
            match tree.get_path(&self.sub) {
                Ok(e) if e.kind() == Some(ObjectType::Tree) => e.id(),
                // La carpeta se quedó sin archivos: git no guarda carpetas
                // vacías, así que se sigue comparando como vacía.
                _ => self.empty_tree,
            }
        };
        self.changes.clear();
        Ok(Some(oid.to_string()))
    }

    fn finish_with_info(&mut self, message: &str) -> Result<super::FinishResult, String> {
        let result = self.finish(message)?;
        let head_branch = self
            .repo
            .head()
            .ok()
            .and_then(|h| h.shorthand().map(str::to_string));
        Ok(super::FinishResult {
            commit_id: result,
            head_branch,
        })
    }
}
