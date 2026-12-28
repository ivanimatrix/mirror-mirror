use git2::{BranchType, Repository, StatusOptions};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Branch {
    pub name: String,
    pub is_head: bool,
    pub summary: String,
    /// (commits por delante, commits por detrás) respecto a su upstream
    pub ahead_behind: Option<(usize, usize)>,
}

#[derive(Clone, Debug)]
pub struct GitInfo {
    pub root: PathBuf,
    pub head: String,
    pub head_summary: String,
    pub detached: bool,
    pub branches: Vec<Branch>,
    /// Rutas (relativas a la carpeta comparada) con cambios sin confirmar.
    pub dirty: HashSet<PathBuf>,
    /// Si se está viendo el contenido de otra rama, su nombre.
    pub snapshot: Option<String>,
}

fn dirty_set(repo: &Repository, folder: &Path) -> HashSet<PathBuf> {
    let mut set = HashSet::new();
    let Some(workdir) = repo.workdir() else {
        return set;
    };
    let (Ok(base), Ok(wd)) = (folder.canonicalize(), workdir.canonicalize()) else {
        return set;
    };
    let Ok(sub) = base.strip_prefix(&wd).map(|p| p.to_path_buf()) else {
        return set;
    };
    let mut opts = StatusOptions::new();
    opts.include_untracked(true).recurse_untracked_dirs(true);
    if let Ok(statuses) = repo.statuses(Some(&mut opts)) {
        for s in statuses.iter() {
            if let Some(p) = s.path() {
                if let Ok(rel) = Path::new(p).strip_prefix(&sub) {
                    set.insert(rel.to_path_buf());
                }
            }
        }
    }
    set
}

/// Devuelve el nombre de la rama activa actual (HEAD) si `folder` está en un repositorio git.
pub fn current_branch(folder: &Path) -> String {
    let Ok(repo) = Repository::discover(folder) else {
        return String::new();
    };
    let head = match repo.head() {
        Ok(h) => h.shorthand().unwrap_or("HEAD").to_string(),
        Err(_) => String::new(),
    };
    head
}

/// Devuelve información git si `folder` está dentro de un repositorio.
pub fn read(folder: &Path) -> Option<GitInfo> {
    let repo = Repository::discover(folder).ok()?;
    let root = repo.workdir()?.to_path_buf();

    let (head, head_summary, detached) = match repo.head() {
        Ok(h) => {
            let commit = h.peel_to_commit().ok();
            let summary = commit
                .map(|c| {
                    let id = c.id().to_string();
                    format!("{} {}", &id[..7.min(id.len())], c.summary().unwrap_or(""))
                })
                .unwrap_or_default();
            (
                h.shorthand().unwrap_or("HEAD").to_string(),
                summary,
                repo.head_detached().unwrap_or(false),
            )
        }
        Err(_) => ("(sin commits)".to_string(), String::new(), false),
    };

    let mut branches = Vec::new();
    if let Ok(iter) = repo.branches(Some(BranchType::Local)) {
        for item in iter.flatten() {
            let (b, _) = item;
            let name = b.name().ok().flatten().unwrap_or("?").to_string();
            let summary = b
                .get()
                .peel_to_commit()
                .ok()
                .map(|c| c.summary().unwrap_or("").to_string())
                .unwrap_or_default();
            let ahead_behind = b.upstream().ok().and_then(|up| {
                let local = b.get().target()?;
                let remote = up.get().target()?;
                repo.graph_ahead_behind(local, remote).ok()
            });
            branches.push(Branch {
                is_head: b.is_head(),
                name,
                summary,
                ahead_behind,
            });
        }
    }

    Some(GitInfo {
        root,
        head,
        head_summary,
        detached,
        branches,
        dirty: dirty_set(&repo, folder),
        snapshot: None,
    })
}

/// Cambia la rama activa de la carpeta (git checkout).
///
/// Usa la estrategia "segura": si hay cambios locales que se sobrescribirían,
/// falla sin modificar nada.
pub fn checkout(folder: &Path, branch: &str) -> Result<(), String> {
    use git2::build::CheckoutBuilder;
    let repo = Repository::discover(folder).map_err(|e| e.to_string())?;
    let refname = format!("refs/heads/{branch}");
    let obj = repo.revparse_single(&refname).map_err(|e| e.to_string())?;
    let mut cb = CheckoutBuilder::new();
    cb.safe();
    repo.checkout_tree(&obj, Some(&mut cb)).map_err(|e| {
        crate::trf!("{e}. Guarda (commit/stash) tus cambios locales e inténtalo de nuevo", e = e)
    })?;
    repo.set_head(&refname).map_err(|e| e.to_string())
}
