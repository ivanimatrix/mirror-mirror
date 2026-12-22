use super::*;
#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "tag_name": "v0.2.0",
        "html_url": "https://github.com/ivanimatrix/mirror-mirror/releases/tag/v0.2.0",
        "body": "Novedades de la versión 0.2.0",
        "assets": [
            {"name": "mirror-mirror-linux-x86_64", "browser_download_url": "https://example.test/linux", "size": 100},
            {"name": "mirror-mirror-linux-x86_64.AppImage", "browser_download_url": "https://example.test/appimage", "size": 200},
            {"name": "mirror-mirror-macos-universal", "browser_download_url": "https://example.test/macos", "size": 300},
            {"name": "mirror-mirror-windows-x64.exe", "browser_download_url": "https://example.test/windows", "size": 400}
        ]
    }"#;

    #[test]
    fn detecta_versiones_mas_nuevas() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.1.1", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
        assert!(!is_newer("0.9.0", "0.9.1"));
    }

    #[test]
    fn interpreta_el_release_de_github() {
        let release = parse_release(SAMPLE).expect("release de prueba");
        assert_eq!(release.version, "0.2.0");
        assert_eq!(release.notes, "Novedades de la versión 0.2.0");
        assert_eq!(release.assets.len(), 4);
    }

    #[test]
    fn elige_el_archivo_segun_el_sistema() {
        let release = parse_release(SAMPLE).expect("release de prueba");
        assert_eq!(
            select_asset(&release, TargetOs::Linux, false)
                .expect("linux")
                .name,
            "mirror-mirror-linux-x86_64"
        );
        assert_eq!(
            select_asset(&release, TargetOs::Linux, true)
                .expect("appimage")
                .name,
            "mirror-mirror-linux-x86_64.AppImage"
        );
        assert_eq!(
            select_asset(&release, TargetOs::Macos, false)
                .expect("macos")
                .name,
            "mirror-mirror-macos-universal"
        );
        assert_eq!(
            select_asset(&release, TargetOs::Windows, false)
                .expect("windows")
                .name,
            "mirror-mirror-windows-x64.exe"
        );
    }

    #[test]
    fn tolera_archivos_con_la_version_delante() {
        let release = parse_release(
            r#"{
                "tag_name": "v1.4.0",
                "html_url": "https://example.test",
                "assets": [
                    {"name": "mirror-mirror-1.4.0-linux-x86_64", "browser_download_url": "https://example.test/linux", "size": 1}
                ]
            }"#,
        )
        .expect("release de prueba");
        assert_eq!(
            select_asset(&release, TargetOs::Linux, false)
                .expect("linux")
                .name,
            "mirror-mirror-1.4.0-linux-x86_64"
        );
    }

    #[test]
    fn la_ventana_de_actualizaciones_se_dibuja() {
        let mut ui = UpdateUi::new();
        ui.open = true;
        ui.available = Some(parse_release(SAMPLE).expect("release de prueba"));
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| ui.show(ctx));
        assert!(ui.open);
    }

    #[cfg(unix)]
    #[test]
    fn reemplaza_el_ejecutable_en_unix() {
        use std::os::unix::fs::PermissionsExt;

        let dir =
            std::env::temp_dir().join(format!("mirror-mirror-update-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("carpeta temporal");
        let app = dir.join("mirror-mirror");
        std::fs::write(&app, b"viejo").expect("binario viejo");
        let release = Release {
            version: "9.9.9".into(),
            html_url: "https://example.test".into(),
            notes: String::new(),
            published_at: "2026-12-18T10:00:00Z".into(),
            assets: Vec::new(),
        };

        let outcome = replace_unix(&app, b"nuevo", &release).expect("reemplazo");
        let restart = match outcome {
            InstallOutcome::Replaced { restart, .. } => restart,
            _ => panic!("se esperaba un reemplazo"),
        };
        assert_eq!(std::fs::read(&restart).expect("leer binario"), b"nuevo");
        let mode = std::fs::metadata(&restart)
            .expect("metadatos")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o755);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reconoce_ejecutables_validos() {
        assert!(has_executable_magic(TargetOs::Linux, b"\x7fELFresto"));
        assert!(has_executable_magic(TargetOs::Windows, b"MZresto"));
        assert!(has_executable_magic(
            TargetOs::Macos,
            &[0xcf, 0xfa, 0xed, 0xfe, 0, 0]
        ));
        assert!(!has_executable_magic(
            TargetOs::Linux,
            b"<html>error</html>"
        ));
        assert!(!has_executable_magic(TargetOs::Windows, b"<html>"));
    }

    #[test]
    fn no_confunde_un_release_sin_version() {
        let result =
            parse_release(r#"{"tag_name": "", "html_url": "https://example.test", "assets": []}"#);
        assert!(result.is_err());
    }
}
