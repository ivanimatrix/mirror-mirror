//! Pruebas de integración de la comparación entre ramas de git.
//!
//! Crean un repositorio temporal con dos ramas, comparan la misma carpeta entre
//! ellas y aplican una diferencia sobre la rama de destino, comprobando que se
//! crea un commit y que la carpeta de trabajo no se toca.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use git2::{BranchType, Repository, Signature};
use mirror_mirror::remote::{connect, Spec};
use mirror_mirror::scan::{compare, Status};

/// Inicia un repositorio temporal sin conversión de fin de línea: en Windows
/// `core.autocrlf` suele estar activo y el checkout escribiría CRLF, lo que
/// haría fallar las comprobaciones de contenido de la carpeta de trabajo.
fn init_repo(dir: &Path) -> Repository {
    let repo = Repository::init(dir).expect("iniciar repo");
    if let Ok(mut cfg) = repo.config() {
        let _ = cfg.set_bool("core.autocrlf", false);
    }
    repo
}

fn commit(
    repo: &Repository,
    refname: &str,
    parent: Option<git2::Oid>,
    files: &[(&str, &[u8])],
) -> git2::Oid {
    use git2::{IndexEntry, IndexTime};

    let mut index = repo.index().expect("índice");
    index.clear().expect("limpiar índice");
    if let Some(p) = parent {
        let tree = repo.find_commit(p).expect("padre").tree().expect("árbol");
        index.read_tree(&tree).expect("leer árbol");
    }
    for (path, data) in files {
        let e = IndexEntry {
            ctime: IndexTime::new(0, 0),
            mtime: IndexTime::new(0, 0),
            dev: 0,
            ino: 0,
            mode: 0o100644,
            uid: 0,
            gid: 0,
            file_size: data.len() as u32,
            id: git2::Oid::zero(),
            flags: 0,
            flags_extended: 0,
            path: path.as_bytes().to_vec(),
        };
        index.add_frombuffer(&e, data).expect("añadir archivo");
    }
    let tree_id = index.write_tree_to(repo).expect("escribir árbol");
    let tree = repo.find_tree(tree_id).expect("buscar árbol");
    let sig = Signature::now("Prueba", "prueba@example.com").expect("firma");
    let parent_commit = parent.map(|p| repo.find_commit(p).expect("commit padre"));
    let parents: Vec<&git2::Commit<'_>> = parent_commit.iter().collect();
    repo.commit(
        Some(refname),
        &sig,
        &sig,
        "commit de prueba",
        &tree,
        &parents,
    )
    .expect("crear commit")
}

fn repo_con_ramas() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().expect("temporal");
    let dir = tmp.path().to_path_buf();
    let repo = init_repo(&dir);
    let _main = commit(
        &repo,
        "refs/heads/main",
        None,
        &[
            ("comun.txt", b"igual\n"),
            ("solo-main.txt", b"desde main\n"),
            ("viejo.txt", b"se borra en la otra rama\n"),
        ],
    );
    let feature = commit(
        &repo,
        "refs/heads/feature",
        None,
        &[
            ("comun.txt", b"igual\n"),
            ("solo-feature.txt", b"desde feature\n"),
        ],
    );
    {
        let c = repo.find_commit(feature).expect("commit feature");
        repo.branch("feature", &c, true).expect("mover feature");
    }
    repo.set_head("refs/heads/main").expect("HEAD en main");
    let mut cb = git2::build::CheckoutBuilder::new();
    cb.force();
    repo.checkout_head(Some(&mut cb)).expect("checkout");
    (tmp, dir)
}

fn spec(dir: &Path, branch: &str) -> Spec {
    Spec::Git {
        dir: dir.to_path_buf(),
        branch: branch.to_string(),
    }
}

fn git_files(repo: &Repository, branch: &str) -> Vec<String> {
    let b = repo.find_branch(branch, BranchType::Local).expect("rama");
    let tree = b.get().peel_to_tree().expect("árbol de rama");
    let mut out = Vec::new();
    tree.walk(git2::TreeWalkMode::PreOrder, |dir, entry| {
        if entry.kind() == Some(git2::ObjectType::Blob) {
            if let Some(name) = entry.name() {
                out.push(format!("{dir}{name}"));
            }
        }
        git2::TreeWalkResult::Ok
    })
    .expect("recorrer árbol");
    out.sort();
    out
}

#[test]
fn compara_la_misma_carpeta_entre_dos_ramas() {
    let (_tmp, dir) = repo_con_ramas();
    let mut left = connect(&spec(&dir, "main")).expect("rama main");
    let mut right = connect(&spec(&dir, "feature")).expect("rama feature");
    let entries = compare(
        left.as_mut(),
        right.as_mut(),
        true,
        false,
        &std::collections::HashSet::new(),
        &std::collections::HashSet::new(),
        &[],
        &[],
        &AtomicBool::new(false),
    )
    .expect("comparar ramas");

    let status = |rel: &str| {
        entries
            .iter()
            .find(|e| e.rel == Path::new(rel))
            .unwrap_or_else(|| panic!("falta {rel}"))
            .status
    };
    assert_eq!(status("comun.txt"), Status::Same);
    assert_eq!(status("solo-main.txt"), Status::LeftOnly);
    assert_eq!(status("solo-feature.txt"), Status::RightOnly);
    assert_eq!(status("viejo.txt"), Status::LeftOnly);
}

#[test]
fn copia_una_diferencia_a_otra_rama_y_crea_un_commit() {
    let (_tmp, dir) = repo_con_ramas();
    let mut src = connect(&spec(&dir, "main")).expect("rama main");
    let mut dst = connect(&spec(&dir, "feature")).expect("rama feature");

    let data = src
        .read(Path::new("solo-main.txt"), 1024)
        .expect("leer origen");
    dst.write(Path::new("solo-main.txt"), &data, None)
        .expect("escribir destino");
    dst.remove_file(Path::new("viejo.txt"))
        .expect("borrar destino");
    let commit = dst
        .finish("pasar cambios desde main")
        .expect("commit")
        .expect("se creó un commit");

    // El commit existe y contiene los cambios, pero la carpeta de trabajo sigue
    // en main y no se ha tocado.
    let repo = Repository::open(&dir).expect("abrir repo");
    let oid = git2::Oid::from_str(&commit).expect("id de commit");
    let c = repo.find_commit(oid).expect("buscar commit");
    assert_eq!(c.message(), Some("pasar cambios desde main"));
    assert_eq!(c.parent_count(), 1);
    assert_eq!(
        git_files(&repo, "feature"),
        vec![
            "comun.txt".to_string(),
            "solo-feature.txt".to_string(),
            "solo-main.txt".to_string(),
        ]
    );
    // La carpeta de trabajo sigue en main, tal y como estaba.
    assert_eq!(
        std::fs::read(dir.join("solo-main.txt")).unwrap(),
        b"desde main\n"
    );
    assert!(dir.join("viejo.txt").exists());
    assert!(!dir.join("solo-feature.txt").exists());
}

#[test]
fn la_comparacion_para_en_subcarpetas_del_repositorio() {
    let tmp = tempfile::tempdir().expect("temporal");
    let dir = tmp.path().to_path_buf();
    let repo = init_repo(&dir);
    let main = commit(
        &repo,
        "refs/heads/main",
        None,
        &[("app/a.txt", b"uno\n"), ("fuera.txt", b"fuera\n")],
    );
    let feature = commit(
        &repo,
        "refs/heads/feature",
        Some(main),
        &[("app/b.txt", b"dos\n")],
    );
    {
        let c = repo.find_commit(feature).expect("commit feature");
        repo.branch("feature", &c, true).expect("mover feature");
    }
    repo.set_head("refs/heads/main").expect("HEAD");
    let mut cb = git2::build::CheckoutBuilder::new();
    cb.force();
    repo.checkout_head(Some(&mut cb)).expect("checkout");

    let app = dir.join("app");
    let mut left = connect(&spec(&app, "main")).expect("rama main");
    let mut right = connect(&spec(&app, "feature")).expect("rama feature");
    let entries = compare(
        left.as_mut(),
        right.as_mut(),
        true,
        false,
        &std::collections::HashSet::new(),
        &std::collections::HashSet::new(),
        &[],
        &[],
        &AtomicBool::new(false),
    )
    .expect("comparar subcarpetas");
    let names: Vec<&str> = entries.iter().map(|e| e.rel.to_str().unwrap()).collect();
    assert!(names.contains(&"a.txt"));
    assert!(names.contains(&"b.txt"));
    assert!(!names.contains(&"fuera.txt"));

    // El commit al aplicar en la rama destino conserva el resto del árbol.
    right
        .write(Path::new("a.txt"), b"uno modificado\n", None)
        .expect("escribir");
    right.finish("cambiar app/a.txt").expect("commit");
    let repo = Repository::open(&dir).expect("abrir repo");
    assert!(git_files(&repo, "feature").contains(&"fuera.txt".to_string()));
    assert!(git_files(&repo, "feature").contains(&"app/a.txt".to_string()));
}
