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
}
