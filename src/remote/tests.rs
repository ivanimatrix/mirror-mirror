use super::sftp::*;
use super::*;
#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use super::*;
    use crate::ssh::{forget_host_key_at, HOST_KEY_MISMATCH};

    fn tmpdir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "mirror-mirror-remote-{}-{name}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    /// Inicia un repositorio temporal sin conversión de fin de línea: en
    /// Windows `core.autocrlf` suele estar activo y el checkout escribiría
    /// CRLF, alterando el contenido de la carpeta de trabajo.
    fn init_repo(dir: &Path) -> Repository {
        let repo = Repository::init(dir).unwrap();
        if let Ok(mut cfg) = repo.config() {
            let _ = cfg.set_bool("core.autocrlf", false);
        }
        repo
    }

    #[test]
    fn renombra_y_borra_carpetas_locales() {
        let dir = tmpdir("gestion");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("sub/a.txt"), b"hola").unwrap();
        let mut f = LocalFs { root: dir.clone() };

        f.rename(Path::new("sub"), Path::new("renombrada")).unwrap();
        assert!(dir.join("renombrada/a.txt").exists());
        assert!(!dir.join("sub").exists());

        f.remove_dir(Path::new("renombrada")).unwrap();
        assert!(!dir.join("renombrada").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn listado_de_un_nivel_para_el_explorador() {
        let dir = tmpdir("explorador");
        fs::create_dir_all(dir.join("zeta")).unwrap();
        fs::create_dir_all(dir.join("Alfa")).unwrap();
        fs::write(dir.join("nota.txt"), b"x").unwrap();
        let mut f = LocalFs { root: dir.clone() };

        let cancel = AtomicBool::new(false);
        let rows = f.list_dir(Path::new(""), &cancel).unwrap();
        // Carpetas primero (ordenadas sin distinguir mayúsculas), luego archivos.
        assert_eq!(
            rows,
            vec![
                ("Alfa".to_string(), true),
                ("zeta".to_string(), true),
                ("nota.txt".to_string(), false),
            ]
        );

        // Solo el contenido inmediato de una subcarpeta.
        fs::create_dir_all(dir.join("Alfa/hija")).unwrap();
        let rows = f.list_dir(Path::new("Alfa"), &cancel).unwrap();
        assert_eq!(rows, vec![("hija".to_string(), true)]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parsea_listado_rapido_de_find() {
        let mut raw = Vec::new();
        for fields in [
            ["d", "4096", "1700000000.5000000000", "755", "src"],
            ["f", "12", "1700000001.0000000000", "644", "src/a.txt"],
            ["f", "3", "1700000002.2500000000", "600", ".git/config"],
        ] {
            for f in fields {
                raw.extend_from_slice(f.as_bytes());
                raw.push(0);
            }
        }
        let map = parse_find_listing(&raw).expect("salida válida");
        assert_eq!(map.len(), 2);
        let (is_dir, meta) = &map[Path::new("src")];
        assert!(*is_dir);
        assert_eq!(meta.size, 4096);
        assert_eq!(meta.mode, Some(0o755));
        let (is_dir, meta) = &map[Path::new("src/a.txt")];
        assert!(!*is_dir);
        assert_eq!(meta.size, 12);
        assert_eq!(meta.mode, Some(0o644));
        let diff = meta
            .modified
            .unwrap()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap();
        assert_eq!(diff.as_secs(), 1_700_000_001);

        // Salida truncada o sin el NUL final: se descarta para usar SFTP.
        assert!(parse_find_listing(b"f\x0012\x001700000001.0\x00644").is_none());
        // Vacío es un listado vacío válido (carpeta sin elementos).
        assert!(parse_find_listing(b"").unwrap().is_empty());
    }

    #[test]
    fn listado_diferido_solo_carga_un_nivel() {
        let dir = tmpdir("lazy");
        fs::create_dir_all(dir.join("padre/hija")).unwrap();
        fs::write(dir.join("padre/hija/fondo.txt"), b"x").unwrap();
        fs::write(dir.join("raiz.txt"), b"hola").unwrap();
        let mut f = LocalFs { root: dir.clone() };

        let cancel = AtomicBool::new(false);
        let raiz = f.list_children(Path::new(""), &cancel).unwrap();
        // La raíz solo devuelve el primer nivel, no el contenido de «padre».
        let nombres: Vec<_> = raiz
            .iter()
            .map(|(p, _, _)| p.to_string_lossy().to_string())
            .collect();
        assert_eq!(nombres, vec!["padre", "raiz.txt"]);
        assert!(raiz
            .iter()
            .all(|(p, _, _)| p != Path::new("padre/hija/fondo.txt")));

        // Al desplegar «padre» se cargan sus hijos inmediatos con metadatos.
        let hijos = f.list_children(Path::new("padre"), &cancel).unwrap();
        assert_eq!(hijos.len(), 1);
        assert_eq!(hijos[0].0, PathBuf::from("padre/hija"));
        assert!(hijos[0].1, "hija debe ser carpeta");

        let archivo = f.list_children(Path::new("padre/hija"), &cancel).unwrap();
        assert_eq!(archivo.len(), 1);
        assert_eq!(archivo[0].0, PathBuf::from("padre/hija/fondo.txt"));
        assert_eq!(archivo[0].2.size, 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ruta_real_permite_subir_hasta_la_raiz() {
        let dir = tmpdir("ruta-real");
        fs::create_dir_all(dir.join("a/b")).unwrap();
        let mut f = LocalFs {
            root: dir.join("a/b"),
        };

        let abs = f.real_dir(Path::new("")).unwrap();
        assert!(abs.ends_with("/a/b"), "ruta real inesperada: {abs}");

        // Normalización de rutas remotas.
        assert_eq!(normalize_remote("/home/usuario/"), "/home/usuario");
        assert_eq!(normalize_remote("/"), "/");
        assert_eq!(normalize_remote(""), "");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detecta_el_error_de_clave_de_host_cambiada() {
        let error = format!("Izquierda: {HOST_KEY_MISMATCH}|servidor.local|2222|La clave cambió");
        let (host, port, message) = parse_host_key_mismatch(&error).unwrap();
        assert_eq!(host, "servidor.local");
        assert_eq!(port, 2222);
        assert_eq!(message, "La clave cambió");
    }

    #[test]
    fn olvida_la_clave_guardada_de_un_host() {
        let dir = tmpdir("known-hosts");
        let path = dir.join("known_hosts");
        fs::write(
            &path,
            "servidor.local ssh-ed25519 AAAA\n[servidor.local]:2222 ssh-ed25519 BBBB\notro.local ssh-ed25519 CCCC\nservidor.local,alias.local ssh-ed25519 DDDD\n",
        )
        .unwrap();

        // El puerto 22 solo borra la entrada sin puerto.
        forget_host_key_at(&path, "servidor.local", 22).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.lines().any(|l| l.starts_with("servidor.local ")));
        assert!(text.contains("[servidor.local]:2222"));
        assert!(text.contains("otro.local"));

        // El puerto explícito borra la entrada con corchetes.
        forget_host_key_at(&path, "servidor.local", 2222).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("servidor.local"));
        assert!(text.contains("otro.local"));
        assert!(text.contains("alias.local ssh-ed25519 DDDD"));

        let _ = fs::remove_dir_all(&dir);
    }

    // ───────────────────────────── Ramas de git ─────────────────────────────

    fn git_commit(
        repo: &Repository,
        refname: &str,
        parent: Option<Oid>,
        files: &[(&str, &[u8])],
    ) -> Oid {
        use git2::{IndexEntry, IndexTime, Signature};
        let mut index = repo.index().unwrap();
        index.clear().unwrap();
        if let Some(p) = parent {
            let commit = repo.find_commit(p).unwrap();
            index.read_tree(&commit.tree().unwrap()).unwrap();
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
                id: Oid::zero(),
                flags: 0,
                flags_extended: 0,
                path: path.as_bytes().to_vec(),
            };
            index.add_frombuffer(&e, data).unwrap();
        }
        let tree_id = index.write_tree_to(repo).unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let sig = Signature::now("Prueba", "prueba@example.com").unwrap();
        let parent_commit = parent.map(|p| repo.find_commit(p).unwrap());
        let parents: Vec<&git2::Commit<'_>> = parent_commit.iter().collect();
        repo.commit(
            Some(refname),
            &sig,
            &sig,
            "commit de prueba",
            &tree,
            &parents,
        )
        .unwrap()
    }

    fn repo_con_ramas(name: &str) -> (PathBuf, Repository, Oid) {
        let dir = tmpdir(name);
        let repo = init_repo(&dir);
        let main = git_commit(
            &repo,
            "refs/heads/main",
            None,
            &[("a.txt", b"viejo"), ("b.txt", b"borrar")],
        );
        {
            let commit = repo.find_commit(main).unwrap();
            repo.branch("feature", &commit, false).unwrap();
        }
        repo.set_head("refs/heads/main").unwrap();
        let mut cb = git2::build::CheckoutBuilder::new();
        cb.force();
        repo.checkout_head(Some(&mut cb)).unwrap();
        (dir, repo, main)
    }

    #[test]
    fn escribe_en_otra_rama_y_crea_un_commit_sin_tocar_la_carpeta_de_trabajo() {
        let (dir, _repo, _main) = repo_con_ramas("git-commit-otra-rama");
        let mut f = connect_git(&dir, "feature").unwrap();
        assert_eq!(f.read(Path::new("a.txt"), 1024).unwrap(), b"viejo");
        f.write(Path::new("a.txt"), b"nuevo", None).unwrap();
        f.remove_file(Path::new("b.txt")).unwrap();
        f.write(Path::new("sub/c.txt"), b"hola", None).unwrap();
        let commit = f.finish("prueba de commit").unwrap().expect("commit");

        let mut g = connect_git(&dir, "feature").unwrap();
        assert_eq!(g.read(Path::new("a.txt"), 1024).unwrap(), b"nuevo");
        assert!(g.read(Path::new("b.txt"), 1024).is_err());
        assert_eq!(g.read(Path::new("sub/c.txt"), 1024).unwrap(), b"hola");

        // La rama activa (main) y su carpeta de trabajo no cambian.
        assert_eq!(fs::read(dir.join("a.txt")).unwrap(), b"viejo");
        assert!(dir.join("b.txt").exists());
        assert!(!dir.join("sub/c.txt").exists());
        assert_eq!(commit.len(), 40);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn aplica_en_la_rama_activa_y_actualiza_la_carpeta_de_trabajo() {
        let (dir, repo, _main) = repo_con_ramas("git-commit-rama-activa");
        let mut f = connect_git(&dir, "main").unwrap();
        f.write(Path::new("a.txt"), b"nuevo", None).unwrap();
        f.write(Path::new("nuevo.txt"), b"x", None).unwrap();
        assert!(f.finish("actualizar main").unwrap().is_some());

        assert_eq!(fs::read(dir.join("a.txt")).unwrap(), b"nuevo");
        assert_eq!(fs::read(dir.join("nuevo.txt")).unwrap(), b"x");
        let mut opts = git2::StatusOptions::new();
        opts.include_untracked(true);
        assert!(repo.statuses(Some(&mut opts)).unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn borra_y_renombra_archivos_de_una_rama_sin_tocar_la_carpeta() {
        let dir = tmpdir("git-borrar-renombrar");
        let repo = init_repo(&dir);
        let main = git_commit(
            &repo,
            "refs/heads/main",
            None,
            &[
                ("dir/a.txt", b"a"),
                ("dir/sub/b.txt", b"b"),
                ("keep.txt", b"k"),
            ],
        );
        {
            let c = repo.find_commit(main).unwrap();
            repo.branch("feature", &c, false).unwrap();
        }
        repo.set_head("refs/heads/main").unwrap();
        let mut cb = git2::build::CheckoutBuilder::new();
        cb.force();
        repo.checkout_head(Some(&mut cb)).unwrap();

        let mut f = connect_git(&dir, "feature").unwrap();
        // La lectura ve los cambios pendientes de la misma operación.
        f.remove_dir(Path::new("dir")).unwrap();
        assert!(f.read(Path::new("dir/a.txt"), 10).is_err());
        f.rename(Path::new("keep.txt"), Path::new("movido.txt"))
            .unwrap();
        assert_eq!(f.read(Path::new("movido.txt"), 10).unwrap(), b"k");
        assert!(f.finish("limpiar y mover").unwrap().is_some());

        let mut g = connect_git(&dir, "feature").unwrap();
        assert!(g.read(Path::new("dir/a.txt"), 10).is_err());
        assert!(g.read(Path::new("dir/sub/b.txt"), 10).is_err());
        assert!(g.read(Path::new("keep.txt"), 10).is_err());
        assert_eq!(g.read(Path::new("movido.txt"), 10).unwrap(), b"k");
        // La carpeta de trabajo (main) sigue igual.
        assert!(dir.join("dir/a.txt").exists());
        assert!(dir.join("keep.txt").exists());
        assert!(!dir.join("movido.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn una_carpeta_inexistente_en_la_rama_se_trata_como_vacia() {
        let dir = tmpdir("git-carpeta-nueva");
        let repo = init_repo(&dir);
        let main = git_commit(&repo, "refs/heads/main", None, &[("raiz.txt", b"raiz")]);
        {
            let c = repo.find_commit(main).unwrap();
            repo.branch("feature", &c, false).unwrap();
        }
        repo.set_head("refs/heads/main").unwrap();
        let mut cb = git2::build::CheckoutBuilder::new();
        cb.force();
        repo.checkout_head(Some(&mut cb)).unwrap();

        // La carpeta existe en el disco, pero no en la rama.
        let app = dir.join("app");
        fs::create_dir_all(&app).unwrap();
        let mut f = connect_git(&app, "feature").unwrap();
        assert!(f.list(&AtomicBool::new(false)).unwrap().is_empty());
        f.write(Path::new("nuevo.txt"), b"hola", None).unwrap();
        assert!(f.finish("crear app").unwrap().is_some());

        let mut g = connect_git(&app, "feature").unwrap();
        assert_eq!(g.read(Path::new("nuevo.txt"), 10).unwrap(), b"hola");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn vaciar_una_subcarpeta_la_deja_como_carpeta_vacia() {
        let dir = tmpdir("git-carpeta-vacia");
        let repo = init_repo(&dir);
        let main = git_commit(&repo, "refs/heads/main", None, &[("app/a.txt", b"a")]);
        {
            let c = repo.find_commit(main).unwrap();
            repo.branch("feature", &c, false).unwrap();
        }
        repo.set_head("refs/heads/main").unwrap();
        let mut cb = git2::build::CheckoutBuilder::new();
        cb.force();
        repo.checkout_head(Some(&mut cb)).unwrap();

        let app = dir.join("app");
        let mut f = connect_git(&app, "feature").unwrap();
        f.remove_file(Path::new("a.txt")).unwrap();
        assert!(f.finish("vaciar app").unwrap().is_some());

        let mut g = connect_git(&app, "feature").unwrap();
        assert!(g.list(&AtomicBool::new(false)).unwrap().is_empty());
        assert!(g.read(Path::new("a.txt"), 10).is_err());
        // La carpeta de trabajo sigue teniendo el archivo.
        assert!(dir.join("app/a.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_aplica_si_la_rama_activa_tiene_cambios_sin_confirmar() {
        let (dir, _repo, _main) = repo_con_ramas("git-commit-sucio");
        fs::write(dir.join("a.txt"), b"cambio local").unwrap();
        let mut f = connect_git(&dir, "main").unwrap();
        f.write(Path::new("b.txt"), b"nuevo", None).unwrap();
        let err = f.finish("no debería").unwrap_err();
        assert!(err.contains("cambios sin confirmar"), "{err}");
        assert_eq!(fs::read(dir.join("b.txt")).unwrap(), b"borrar");
        let _ = fs::remove_dir_all(&dir);
    }
}
