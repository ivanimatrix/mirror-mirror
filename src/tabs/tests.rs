use super::*;
#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use super::*;

    /// Al pasar el ratón por una pestaña de archivo el cursor es de mano,
    /// no el cursor de escritura del editor.
    #[test]
    fn la_pestana_muestra_cursor_de_mano() {
        let mut app = App::new();
        app.tabs.clear();
        app.next_tab_id = 1;
        let f = |name: &str| FileRef {
            spec: Spec::Local(PathBuf::from("/tmp")),
            rel: PathBuf::from(name),
            exists: true,
        };
        app.tabs.push(FileTab {
            id: 1,
            left: f("a.txt"),
            right: f("b.txt"),
            diff: Some(DiffView::from_texts("uno\n", "dos\n", true, true, true)),
            rx: None,
            hl_rx: None,
            hl_done: true,
            hl_version: 0,
            stamp_l: None,
            stamp_r: None,
            ext_l: false,
            ext_r: false,
        });
        app.active = 1;

        let ctx = egui::Context::default();
        let mut run = || {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
                events: vec![egui::Event::PointerMoved(pos2(100.0, 12.0))],
                ..Default::default()
            };
            ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    app.tab_bar(ui);
                });
            })
        };
        // La primera pasada coloca los widgets; la segunda ya conoce el hover.
        let _ = run();
        let out = run();
        assert_eq!(
            out.platform_output.cursor_icon,
            egui::CursorIcon::PointingHand,
            "la pestaña debe mostrar el cursor de mano"
        );
    }

    /// Carpeta temporal propia para cada prueba.
    fn tmpdir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mirror-mirror-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn tab_with_files(dir: &Path, dv: DiffView) -> App {
        let mut app = App::new();
        app.tabs.clear();
        app.next_tab_id = 1;
        let f = |name: &str| FileRef {
            spec: Spec::Local(dir.to_path_buf()),
            rel: PathBuf::from(name),
            exists: true,
        };
        let mut tab = FileTab {
            id: 1,
            left: f("a.txt"),
            right: f("b.txt"),
            diff: Some(dv),
            rx: None,
            hl_rx: None,
            hl_done: true,
            hl_version: 0,
            stamp_l: None,
            stamp_r: None,
            ext_l: false,
            ext_r: false,
        };
        tab.reset_stamps();
        app.tabs.push(tab);
        app.active = 1;
        app.last_watch = None;
        app
    }

    #[test]
    fn detecta_cambio_externo_y_pide_recargar() {
        let dir = tmpdir("detecta");
        let (pa, pb) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&pa, "uno\n").unwrap();
        std::fs::write(&pb, "uno\n").unwrap();
        let mut app = tab_with_files(
            &dir,
            DiffView::from_texts("uno\n", "uno\n", true, true, true),
        );

        std::fs::write(&pa, "uno\ndos\n").unwrap();
        app.poll_external_changes(&egui::Context::default());

        assert!(
            app.tabs[0].ext_l,
            "debe detectar el cambio del lado izquierdo"
        );
        let c = app.ext_prompt.as_ref().expect("debe pedir confirmación");
        assert_eq!(c.tab_id, 1);
        assert!(c.left && !c.right);

        // Recargar relee el archivo del disco.
        let ctx = egui::Context::default();
        app.accept_external_change(&ctx);
        assert!(app.ext_prompt.is_none());
        let d = app.tabs[0].diff.as_ref().unwrap();
        assert_eq!(d.buf_l, "uno\ndos\n");
        assert!(!d.dirty_l);
        assert_eq!(app.tabs[0].stamp_l, file_stamp(&pa));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_avisa_si_la_pestana_no_tiene_el_foco() {
        let dir = tmpdir("sin-foco");
        let pa = dir.join("a.txt");
        let pb = dir.join("b.txt");
        std::fs::write(&pa, "uno\n").unwrap();
        std::fs::write(&pb, "uno\n").unwrap();
        let mut app = tab_with_files(
            &dir,
            DiffView::from_texts("uno\n", "uno\n", true, true, true),
        );
        app.active = 0;

        std::fs::write(&pa, "uno\ndos\n").unwrap();
        app.poll_external_changes(&egui::Context::default());
        assert!(app.tabs[0].ext_l);
        assert!(app.ext_prompt.is_none(), "sin foco no debe abrir el aviso");

        // Al volver a la pestaña sí se pregunta.
        app.active = 1;
        app.last_watch = None;
        app.poll_external_changes(&egui::Context::default());
        assert!(
            app.ext_prompt.is_some(),
            "al enfocar la pestaña debe avisar"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recargar_un_lado_conserva_ediciones_del_otro() {
        let dir = tmpdir("conserva");
        let pa = dir.join("a.txt");
        let pb = dir.join("b.txt");
        std::fs::write(&pa, "uno\n").unwrap();
        std::fs::write(&pb, "uno\n").unwrap();
        let mut dv = DiffView::from_texts("uno\n", "uno\n", true, true, true);
        dv.set_caret(false, 0, 0, false);
        dv.insert_text("editado ", 0.0);
        assert!(dv.dirty_r);
        let mut app = tab_with_files(&dir, dv);

        std::fs::write(&pa, "uno\ndos\n").unwrap();
        app.poll_external_changes(&egui::Context::default());
        app.accept_external_change(&egui::Context::default());

        let d = app.tabs[0].diff.as_ref().unwrap();
        assert_eq!(d.buf_l, "uno\ndos\n", "el lado cambiado se relee");
        assert!(
            d.buf_r.contains("editado"),
            "el otro lado conserva sus ediciones"
        );
        assert!(d.dirty_r, "el otro lado sigue pendiente de guardar");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_recargar_actualiza_la_referencia() {
        let dir = tmpdir("no-recargar");
        let pa = dir.join("a.txt");
        let pb = dir.join("b.txt");
        std::fs::write(&pa, "uno\n").unwrap();
        std::fs::write(&pb, "uno\n").unwrap();
        let mut app = tab_with_files(
            &dir,
            DiffView::from_texts("uno\n", "uno\n", true, true, true),
        );

        std::fs::write(&pa, "uno\ndos\n").unwrap();
        app.poll_external_changes(&egui::Context::default());
        assert!(app.ext_prompt.is_some());
        app.dismiss_external_change(1);
        assert!(app.ext_prompt.is_none());
        assert!(!app.tabs[0].ext_l);

        // No vuelve a preguntar por el mismo cambio.
        app.last_watch = None;
        app.poll_external_changes(&egui::Context::default());
        assert!(app.ext_prompt.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cambiar_a_base_de_datos_pide_confirmacion_si_hay_cambios() {
        let dir = tmpdir("switch-sucio");
        let mut dv = DiffView::from_texts("uno\n", "uno\n", true, true, true);
        dv.set_caret(false, 0, 0, false);
        dv.insert_text("editado ", 0.0);
        let mut app = tab_with_files(&dir, dv);

        app.request_view_switch(ViewTarget::Database, &egui::Context::default());
        assert!(app.view_switch.is_some(), "debe pedir confirmación");
        assert!(!app.db_compare_open, "no cambia de vista sin confirmar");
        assert_eq!(app.tabs.len(), 1, "las pestañas siguen abiertas");
        let dirty = app.dirty_tabs();
        assert_eq!(dirty.len(), 1);
        assert!(dirty[0].3, "el lado derecho tiene cambios");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cambiar_a_base_de_datos_sin_cambios_cierra_las_pestanas() {
        let dir = tmpdir("switch-limpio");
        let mut app = tab_with_files(
            &dir,
            DiffView::from_texts("uno\n", "uno\n", true, true, true),
        );

        app.request_view_switch(ViewTarget::Database, &egui::Context::default());
        assert!(app.db_compare_open, "abre la vista de base de datos");
        assert!(app.view_switch.is_none(), "no hay nada que confirmar");
        assert!(app.tabs.is_empty(), "las pestañas de archivos se cierran");
        assert_eq!(app.active, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn guardar_y_continuar_guarda_los_cambios_antes_de_cerrar() {
        let dir = tmpdir("switch-guardar");
        let pa = dir.join("a.txt");
        let pb = dir.join("b.txt");
        std::fs::write(&pa, "uno\n").unwrap();
        std::fs::write(&pb, "uno\n").unwrap();
        let mut dv = DiffView::from_texts("uno\n", "uno\n", true, true, true);
        dv.set_caret(false, 0, 0, false);
        dv.insert_text("editado ", 0.0);
        let mut app = tab_with_files(&dir, dv);

        let saved = app
            .save_dirty_tabs_blocking(&egui::Context::default())
            .expect("debe guardar");
        assert_eq!(saved, 1);
        let texto = std::fs::read_to_string(&pb).unwrap();
        assert!(
            texto.contains("editado"),
            "el archivo guardado tiene la edición"
        );

        app.apply_view_switch(ViewTarget::Database, &egui::Context::default());
        assert!(app.db_compare_open);
        assert!(app.tabs.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ruta_escrita_a_mano_en_local_actualiza_la_referencia() {
        let dir = tmpdir("ruta-manual");
        let pa = dir.join("a.txt");
        let pb = dir.join("b.txt");
        std::fs::write(&pa, "uno\n").unwrap();
        std::fs::write(&pb, "dos\n").unwrap();
        let cur = FileRef {
            spec: Spec::Local(dir.clone()),
            rel: PathBuf::from("a.txt"),
            exists: true,
        };
        let new = ref_from_path_text(&cur, &pb.display().to_string()).unwrap();
        assert_eq!(new.key(), pb.display().to_string());
        assert_eq!(new.rel, PathBuf::from("b.txt"));
        assert!(new.exists, "el archivo existe en disco");

        let missing =
            ref_from_path_text(&cur, &dir.join("no-existe.txt").display().to_string()).unwrap();
        assert_eq!(
            missing.key(),
            dir.join("no-existe.txt").display().to_string()
        );
        assert!(
            !missing.exists,
            "una ruta local inexistente se marca como ausente"
        );

        assert!(ref_from_path_text(&cur, "   ").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ruta_escrita_a_mano_en_remoto_acepta_uri_o_ruta_relativa() {
        let spec = Spec::Sftp(crate::remote::ConnInfo {
            host: "servidor".into(),
            port: 22,
            user: "usuario".into(),
            password: String::new(),
            auth: crate::remote::Auth::Password,
            key_path: String::new(),
            passphrase: String::new(),
            remote_path: "/var/www/sitio".into(),
            secure: false,
        });
        let cur = FileRef {
            spec: spec.clone(),
            rel: PathBuf::from("tramites/listado.php"),
            exists: true,
        };
        let base = spec.describe();
        let base = base.trim_end_matches('/');

        let full = ref_from_path_text(&cur, &format!("{base}/tramites/otro.php")).unwrap();
        assert_eq!(full.rel, PathBuf::from("tramites/otro.php"));
        assert!(full.spec == spec);

        let relative = ref_from_path_text(&cur, "tramites/otro.php").unwrap();
        assert_eq!(relative.rel, PathBuf::from("tramites/otro.php"));

        let with_slash = ref_from_path_text(&cur, "/tramites/otro.php").unwrap();
        assert_eq!(with_slash.rel, PathBuf::from("tramites/otro.php"));

        assert!(
            ref_from_path_text(&cur, "sftp://otro@servidor:22/tramites/otro.php").is_err(),
            "no debe aceptar una URI de otro sitio"
        );
        assert!(ref_from_path_text(&cur, base).is_err());
    }

    #[test]
    fn abre_edita_y_guarda_archivos_no_utf8_conservando_codificacion() {
        let dir = tmpdir("no-utf8");
        std::fs::write(dir.join("a.txt"), b"caf\xe9\n").unwrap();
        std::fs::write(dir.join("b.txt"), b"caf\xe8\n").unwrap();
        let f = |name: &str| FileRef {
            spec: Spec::Local(dir.clone()),
            rel: PathBuf::from(name),
            exists: true,
        };
        let mut dv = load_diff(&f("a.txt"), &f("b.txt"));
        assert!(dv.note.is_none(), "debe abrir el archivo no UTF-8");
        assert!(dv.editable, "se debe poder editar conservando su codificación");
        assert_eq!(dv.encoding(true), crate::analysis::Encoding::Latin1);
        assert_eq!(dv.encoding(false), crate::analysis::Encoding::Latin1);
        assert_eq!(dv.lines_l[0], "café");
        assert_eq!(dv.lines_r[0], "cafè");
        assert!(dv.added > 0 || dv.removed > 0, "debe mostrar la diferencia");

        // Editar el lado izquierdo y guardarlo: debe escribirse en Latin-1,
        // no en UTF-8, conservando los bytes de los caracteres existentes.
        dv.set_caret(true, 0, 0, false);
        dv.insert_text("¡", 0.0);
        assert!(dv.dirty(true));
        let mut app = tab_with_files(&dir, dv);
        let ctx = egui::Context::default();
        let saved = app
            .save_dirty_tabs_blocking(&ctx)
            .expect("debe guardar el archivo no UTF-8");
        assert_eq!(saved, 1);
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"\xA1caf\xE9\n");
        assert_eq!(std::fs::read(dir.join("b.txt")).unwrap(), b"caf\xE8\n");
        let d = app.tabs[0].diff.as_ref().unwrap();
        assert!(!d.dirty(true));
        assert_eq!(d.encoding(true), crate::analysis::Encoding::Latin1);

        // La vista se dibuja y el archivo se sigue abriendo aunque no sea UTF-8.
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                app.file_view(ui, 1);
            });
        });
        assert!(
            app.tabs[0].diff.as_ref().unwrap().dbg_painted,
            "la vista debe dibujar el diff aunque el archivo no sea UTF-8"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cambiar_codificacion_convierte_el_archivo_al_guardar() {
        let dir = tmpdir("cambiar-enc");
        std::fs::write(dir.join("a.txt"), "café\n").unwrap();
        std::fs::write(dir.join("b.txt"), "café\n").unwrap();
        let f = |name: &str| FileRef {
            spec: Spec::Local(dir.clone()),
            rel: PathBuf::from(name),
            exists: true,
        };
        let mut dv = load_diff(&f("a.txt"), &f("b.txt"));
        assert_eq!(dv.encoding(true), crate::analysis::Encoding::Utf8);
        assert!(!dv.dirty(true));
        dv.set_encoding(true, crate::analysis::Encoding::Latin1);
        assert!(dv.dirty(true), "cambiar la codificación es un cambio pendiente");
        let mut app = tab_with_files(&dir, dv);
        let saved = app
            .save_dirty_tabs_blocking(&egui::Context::default())
            .expect("debe guardar");
        assert_eq!(saved, 1);
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"caf\xE9\n");
        assert_eq!(std::fs::read(dir.join("b.txt")).unwrap(), "café\n".as_bytes());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn guardar_no_corrompe_si_la_codificacion_no_representa_el_texto() {
        let dir = tmpdir("enc-error");
        std::fs::write(dir.join("a.txt"), b"caf\xe9\n").unwrap();
        std::fs::write(dir.join("b.txt"), b"caf\xe8\n").unwrap();
        let f = |name: &str| FileRef {
            spec: Spec::Local(dir.clone()),
            rel: PathBuf::from(name),
            exists: true,
        };
        let mut dv = load_diff(&f("a.txt"), &f("b.txt"));
        // El euro no cabe en Latin-1: guardar debe fallar sin tocar el archivo.
        dv.set_caret(true, 0, 0, false);
        dv.insert_text("€", 0.0);
        assert!(dv.try_bytes(true).is_err());
        let mut app = tab_with_files(&dir, dv);
        let err = app
            .save_dirty_tabs_blocking(&egui::Context::default())
            .expect_err("no debe guardar caracteres irrepresentables");
        assert!(err.contains("no se puede representar"), "error: {err}");
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"caf\xe9\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn las_flechas_de_desplazamiento_van_a_la_derecha_y_no_se_mezclan() {
        let mut app = App::new();
        app.tabs.clear();
        app.next_tab_id = 1;
        for i in 0..24 {
            let f = |name: &str| FileRef {
                spec: Spec::Local(PathBuf::from("/tmp")),
                rel: PathBuf::from(name),
                exists: true,
            };
            app.tabs.push(FileTab {
                id: i + 1,
                left: f(&format!("archivo_izquierdo_con_nombre_largo_{i}.txt")),
                right: f(&format!("archivo_derecho_con_nombre_largo_{i}.txt")),
                diff: Some(DiffView::from_texts("uno\n", "dos\n", true, true, true)),
                rx: None,
                hl_rx: None,
                hl_done: true,
                hl_version: 0,
                stamp_l: None,
                stamp_r: None,
                ext_l: false,
                ext_r: false,
            });
        }

        let ctx = egui::Context::default();
        let mut bar_rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(0.0, 0.0));
        let mut run = || {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 400.0))),
                ..Default::default()
            };
            ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    bar_rect = ui.max_rect();
                    app.tab_bar(ui);
                });
            });
        };
        let _ = run();
        let _ = run();

        assert_eq!(app.tab_scroll_count, 2, "deben mostrarse ambas flechas");
        let left = app.dbg.tab_scroll_left.expect("flecha izquierda");
        let right = app.dbg.tab_scroll_right.expect("flecha derecha");
        assert!(
            left.right() <= right.left() + 0.1,
            "las flechas no deben solaparse: {left:?} vs {right:?}"
        );
        assert!(
            (right.right() - bar_rect.right()).abs() < 1.0,
            "la flecha derecha debe quedar pegada al borde derecho: {right:?} vs {bar_rect:?}"
        );
        assert!(
            left.left() >= bar_rect.center().x,
            "las flechas deben estar en la mitad derecha de la interfaz: {left:?}"
        );
    }

    #[test]
    fn sin_desbordamiento_no_hay_flechas_y_el_desplazamiento_se_resetea() {
        let mut app = App::new();
        app.tabs.clear();
        app.tab_scroll_x = 120.0;
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 400.0))),
            ..Default::default()
        };
        ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                app.tab_bar(ui);
            });
        });
        assert_eq!(app.tab_scroll_count, 0);
        assert!(app.dbg.tab_scroll_left.is_none());
        assert!(app.dbg.tab_scroll_right.is_none());
        assert_eq!(app.tab_scroll_x, 0.0);
    }
}
