#![allow(unused_imports)]
use super::super::*;
use super::common::*;
use crate::scan::{Entry, Meta, Status};
use std::path::PathBuf;

#[test]
fn ui_filtro_local_del_arbol() {
    use super::egui;
    use crate::treeview::{SideTree, TreeRow};
    use egui::Modifiers;

    let rows = vec![
        TreeRow {
            rel: PathBuf::from("a.txt"),
            is_dir: false,
            size: 1,
            modified: None,
            depth: 0,
        },
        TreeRow {
            rel: PathBuf::from("sub"),
            is_dir: true,
            size: 0,
            modified: None,
            depth: 0,
        },
        TreeRow {
            rel: PathBuf::from("sub/b.txt"),
            is_dir: false,
            size: 1,
            modified: None,
            depth: 1,
        },
    ];

    let mut app = super::App::new();
    app.tree_mode = true;
    app.tree_l = SideTree {
        rows: rows.clone(),
        label: "izquierda".into(),
        ..Default::default()
    };
    app.tree_r = SideTree {
        rows,
        label: "derecha".into(),
        ..Default::default()
    };

    let ctx = egui::Context::default();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    assert_eq!(
        app.dbg.rows.len(),
        4,
        "sin filtro se ven a.txt y la carpeta sub (plegada) por lado"
    );

    app.tree_filter = "a.txt".into();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    assert_eq!(
        app.dbg.rows.len(),
        2,
        "el filtro local debe ocultar las filas que no coinciden en cada lado"
    );

    // Al filtrar por una carpeta se muestran también sus descendientes,
    // aunque estuviera plegada.
    app.tree_filter = "sub".into();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    assert_eq!(
        app.dbg.rows.len(),
        4,
        "el filtro abre los ancestros de las coincidencias"
    );

    app.tree_filter.clear();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    assert_eq!(
        app.dbg.rows.len(),
        4,
        "al limpiar el filtro vuelve el plegado real"
    );
}

#[test]
fn ui_modo_arbol_se_muestra_tras_una_comparacion_previa() {
    use super::egui;
    use crate::treeview::{SideTree, TreeRow};
    use egui::Modifiers;

    let mut app = super::App::new();
    // Hay una comparación anterior cargada (p. ej. de un sitio remoto).
    app.entries = vec![Entry {
        rel: PathBuf::from("anterior.txt"),
        is_dir: false,
        depth: 0,
        left: Some(Meta::default()),
        right: Some(Meta::default()),
        status: Status::Same,
        text_diff: false,
        has_diff: false,
        relocation: None,
        pending: false,
        excluded: false,
    }];
    // El usuario acaba de elegir "Este equipo" y se listó otra carpeta.
    app.tree_mode = true;
    let rows = vec![TreeRow {
        rel: PathBuf::from("nuevo.txt"),
        is_dir: false,
        size: 1,
        modified: None,
        depth: 0,
    }];
    app.tree_l = SideTree {
        rows: rows.clone(),
        label: "izquierda".into(),
        ..Default::default()
    };
    app.tree_r = SideTree {
        rows,
        label: "derecha".into(),
        ..Default::default()
    };

    let ctx = egui::Context::default();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);

    // Debe mostrarse el árbol recién listado (una fila por lado), no la
    // única fila de la comparación anterior.
    assert_eq!(
        app.dbg.rows.len(),
        2,
        "el modo árbol debe mostrarse aunque exista una comparación previa"
    );
}

#[test]
fn ui_enlace_entre_paneles_del_arbol() {
    use super::egui;
    use crate::treeview::{SideTree, TreeRow};
    use egui::Modifiers;

    let rows = vec![
        TreeRow {
            rel: PathBuf::from("a.txt"),
            is_dir: false,
            size: 1,
            modified: None,
            depth: 0,
        },
        TreeRow {
            rel: PathBuf::from("b.txt"),
            is_dir: false,
            size: 1,
            modified: None,
            depth: 0,
        },
    ];
    let mut app = super::App::new();
    app.tree_mode = true;
    app.tree_l = SideTree {
        rows: rows.clone(),
        label: "izquierda".into(),
        ..Default::default()
    };
    app.tree_r = SideTree {
        rows,
        label: "derecha".into(),
        ..Default::default()
    };

    let ctx = egui::Context::default();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    assert_eq!(app.dbg.rows.len(), 4);
    assert!(app.tree_r.scroll_to.is_none());

    // Clic simple en la primera fila de la izquierda: el panel derecho
    // debe desplazarse hasta la misma ruta.
    let rect = app.dbg.rows[0];
    ui_click(&mut app, &ctx, rect.center(), false, false, false);
    assert_eq!(
        app.tree_r.scroll_to,
        Some(PathBuf::from("a.txt")),
        "el clic en un lado debe enlazar y desplazar el contraparte"
    );
    assert!(app.tree_selected.contains(&PathBuf::from("a.txt")));
}

#[test]
fn listado_de_arbol_expande_carpetas_antes_de_comparar() {
    use super::egui;
    let dir = tempfile::tempdir().expect("carpeta temporal");
    std::fs::create_dir_all(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/archivo.txt"), b"hola").unwrap();

    let mut app = super::App::new();
    app.cfg_l.path = dir.path().display().to_string();
    let ctx = egui::Context::default();
    super::install_fonts(&ctx);
    app.list_side(true, &ctx);

    let wait = |app: &mut super::App, pred: &dyn Fn(&super::App) -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !pred(app) && std::time::Instant::now() < deadline {
            app.poll_trees();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.poll_trees();
    };
    wait(&mut app, &|a| !a.tree_l.rows.is_empty());
    assert!(
        app.tree_l
            .rows
            .iter()
            .any(|r| r.rel == std::path::Path::new("sub") && r.is_dir),
        "la raíz debe listarse en segundo plano"
    );
    assert!(app.spec_l.is_none(), "aún no hay comparación");
    assert!(
        app.tree_l.loader.is_some(),
        "el listado debe conservar un cargador reutilizable"
    );

    // Desplegar «sub» antes de comparar debe cargar su contenido con el mismo
    // cargador (sin depender de spec_l y sin reconectar).
    app.tree_l.expanded.insert(PathBuf::from("sub"));
    ui_render(&mut app, &ctx, vec![], egui::Modifiers::default(), false);
    wait(&mut app, &|a| {
        a.tree_l
            .rows
            .iter()
            .any(|r| r.rel == std::path::Path::new("sub/archivo.txt"))
    });
    assert!(
        app.tree_l
            .rows
            .iter()
            .any(|r| r.rel == std::path::Path::new("sub/archivo.txt")),
        "al desplegar debe cargarse el hijo de la carpeta"
    );
    assert!(
        app.tree_l.loader.is_some(),
        "la conexión del cargador se mantiene entre expansiones"
    );
}

#[test]
fn cambiar_ruta_en_comparacion_relanza_comparacion() {
    use super::egui;
    use crate::remote::Spec;
    use egui::Modifiers;

    let base = tempfile::tempdir().expect("carpeta temporal");
    let l1 = base.path().join("l1");
    let l2 = base.path().join("l2");
    let r = base.path().join("r");
    for d in [&l1, &l2, &r] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(l1.join("a.txt"), "uno\n").unwrap();
    std::fs::write(r.join("a.txt"), "uno\n").unwrap();
    std::fs::write(l2.join("b.txt"), "dos\n").unwrap();
    std::fs::write(r.join("b.txt"), "distinto\n").unwrap();

    let m = || Some(Meta::default());
    let mut app = super::App::new();
    app.autostart = false;
    app.cfg_l.path = l1.display().to_string();
    app.cfg_r.path = r.display().to_string();
    app.spec_l = Some(Spec::Local(l1.clone()));
    app.spec_r = Some(Spec::Local(r.clone()));
    app.entries = vec![entry("a.txt", false, m(), m(), Status::Same)];

    let ctx = egui::Context::default();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let field = app
        .dbg
        .path_l
        .expect("no se dibujó el campo de ruta izquierdo");
    ui_click(&mut app, &ctx, field.center(), false, false, false);

    // Escribir otra ruta a mano y confirmar con Enter.
    app.cfg_l.path = l2.display().to_string();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    ui_render(
        &mut app,
        &ctx,
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        }],
        Modifiers::default(),
        false,
    );

    eprintln!(
        "DBG scanning={} tree_mode={} msg={} l={:?} r={:?} spec_l={:?}",
        app.scanning,
        app.tree_mode,
        app.msg,
        app.cfg_l.path,
        app.cfg_r.path,
        app.spec_l.as_ref().map(|s| s.describe())
    );
    assert!(
        app.scanning,
        "al cambiar la ruta a mano debe lanzar la nueva comparación"
    );
    assert!(
        !app.tree_mode,
        "no debe quedarse en el listado de árbol tras confirmar la ruta"
    );
    assert!(
        app.pending
            .as_ref()
            .is_some_and(|(l, _)| *l == Spec::Local(l2.clone())),
        "la nueva comparación debe usar la carpeta recién escrita"
    );

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.scanning && std::time::Instant::now() < deadline {
        app.poll(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.poll(&ctx);
    assert!(!app.scanning, "la comparación debe terminar: {}", app.msg);
    assert!(app.spec_l.as_ref() == Some(&Spec::Local(l2)));
    assert!(
        app.entries.iter().any(|e| e.rel == PathBuf::from("b.txt")),
        "la tabla debe mostrar el contenido de la nueva carpeta"
    );
}

#[test]
fn ui_ventana_de_ayuda() {
    use super::egui;
    let mut app = super::App::new();
    app.show_help = true;
    let ctx = egui::Context::default();
    super::install_fonts(&ctx);
    let base = || super::egui::RawInput {
        screen_rect: Some(super::egui::Rect::from_min_size(
            super::egui::pos2(0.0, 0.0),
            super::egui::vec2(1200.0, 900.0),
        )),
        ..Default::default()
    };
    // Primer frame: la ventana se dibuja y permanece abierta.
    let _ = ctx.run(base(), |ctx| app.help_window(ctx));
    assert!(app.show_help, "sin Escape ni Cerrar la ayuda sigue abierta");

    // Segundo frame con Escape: se cierra.
    let mut input = base();
    input.events.push(super::egui::Event::Key {
        key: super::egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: super::egui::Modifiers::default(),
    });
    let _ = ctx.run(input, |ctx| app.help_window(ctx));
    assert!(!app.show_help, "Escape cierra la ventana de ayuda");
}

#[test]
fn ui_vista_comparar_base_de_datos() {
    use super::egui;
    let mut app = super::App::new();
    app.db_compare_open = true;
    let ctx = egui::Context::default();
    super::install_fonts(&ctx);
    let base = || super::egui::RawInput {
        screen_rect: Some(super::egui::Rect::from_min_size(
            super::egui::pos2(0.0, 0.0),
            super::egui::vec2(1200.0, 900.0),
        )),
        ..Default::default()
    };
    // Primer frame: la vista de base de datos ocupa el panel central.
    let _ = ctx.run(base(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| app.db_compare_view(ui));
        app.db_compare_child_windows(ctx);
    });
    assert!(
        app.db_compare_open,
        "la vista de base de datos ocupa el panel central"
    );

    // Escape ya no cambia de vista: el cambio se hace desde el menú.
    let mut input = base();
    input.events.push(super::egui::Event::Key {
        key: super::egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: super::egui::Modifiers::default(),
    });
    let _ = ctx.run(input, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| app.db_compare_view(ui));
        app.db_compare_child_windows(ctx);
    });
    assert!(
        app.db_compare_open,
        "Escape no cambia de vista; se cambia desde Archivo > Nueva comparación"
    );
}

#[test]
fn ui_carpetas_y_base_de_datos_se_reemplazan() {
    use super::egui;
    let mut app = super::App::new();
    assert!(!app.db_compare_open, "la app abre en la vista de carpetas");
    assert_eq!(app.active, 0);

    let ctx = egui::Context::default();
    super::install_fonts(&ctx);
    let base = || super::egui::RawInput {
        screen_rect: Some(super::egui::Rect::from_min_size(
            super::egui::pos2(0.0, 0.0),
            super::egui::vec2(1200.0, 900.0),
        )),
        ..Default::default()
    };
    for _ in 0..3 {
        let _ = ctx.run(base(), |ctx| {
            egui::TopBottomPanel::top("top_cycle_test").show(ctx, |ui| app.top_bar(ui));
            egui::TopBottomPanel::top("toolbar_cycle_test").show(ctx, |ui| app.ide_toolbar(ui));
        });
    }
    assert!(
        app.dbg.compare_button.is_some(),
        "la vista de carpetas muestra el botón Comparar"
    );

    app.db_compare_open = true;
    let _ = ctx.run(base(), |ctx| {
        egui::TopBottomPanel::top("top_cycle_test").show(ctx, |ui| app.top_bar(ui));
        egui::TopBottomPanel::top("toolbar_cycle_test").show(ctx, |ui| app.ide_toolbar(ui));
    });
    assert!(
        app.dbg.compare_button.is_none(),
        "la vista de BD reemplaza los paneles de carpetas"
    );

    app.db_compare_open = false;
    app.active = 0;
    let _ = ctx.run(base(), |ctx| {
        egui::TopBottomPanel::top("top_cycle_test").show(ctx, |ui| app.top_bar(ui));
        egui::TopBottomPanel::top("toolbar_cycle_test").show(ctx, |ui| app.ide_toolbar(ui));
    });
    assert!(
        app.dbg.compare_button.is_some(),
        "la vista de carpetas vuelve con su botón Comparar"
    );
}

#[test]
fn ui_administrar_sitios() {
    use super::egui;
    use crate::profiles::Profile;
    let mut app = super::App::new();
    app.sites = vec![Profile {
        name: "producción".into(),
        kind: "sftp".into(),
        host: "servidor.com".into(),
        port: "22".into(),
        user: "ivan".into(),
        auth: "password".into(),
        remote_path: "/srv/proyecto".into(),
        last_used: Some("2026-12-05 12:42".into()),
        ..Default::default()
    }];
    app.site_manager = true;
    let ctx = egui::Context::default();
    super::install_fonts(&ctx);
    let input = super::egui::RawInput {
        screen_rect: Some(super::egui::Rect::from_min_size(
            super::egui::pos2(0.0, 0.0),
            super::egui::vec2(1280.0, 840.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.site_windows(ctx));
    assert!(app.site_manager, "la ventana sigue abierta sin Escape");
}

#[test]
fn ui_buscador_modal_nuevo() {
    use super::egui;
    let mut app = super::App::new();
    let mut p = super::SearchPrompt::new();
    p.query = "config".into();
    app.search_prompt = Some(p);
    let ctx = egui::Context::default();
    super::install_fonts(&ctx);
    let input = super::egui::RawInput {
        screen_rect: Some(super::egui::Rect::from_min_size(
            super::egui::pos2(0.0, 0.0),
            super::egui::vec2(1280.0, 840.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| app.search_window(ctx));
    assert!(
        app.search_prompt.is_some(),
        "el buscador sigue abierto sin Escape"
    );
}

#[test]
fn preview_diff_solo_cambios() {
    let a = "uno\ndos\ntres\ncuatro\n";
    let b = "uno\ndos CAMBIADO\ntres\ncuatro\n";
    let lines = super::diff_preview(a, b);
    assert!(!lines.is_empty());
    assert!(
        lines.iter().all(|l| l.kind != 0),
        "la vista previa no debe incluir líneas iguales"
    );
    assert!(lines.iter().any(|l| l.kind == 1), "debe haber eliminadas");
    assert!(lines.iter().any(|l| l.kind == 2), "debe haber añadidas");
    // El texto igual («uno», «tres», «cuatro») no aparece.
    assert!(lines
        .iter()
        .all(|l| l.text != "uno" && l.text != "tres" && l.text != "cuatro"));
}

#[test]
fn preview_diff_ignora_los_saltos_de_linea() {
    // Mismo contenido con CRLF a la izquierda y LF a la derecha: no hay cambios.
    let lines = super::diff_preview("uno\r\ndos\r\n", "uno\ndos\n");
    assert!(
        lines.is_empty(),
        "las diferencias de salto de línea no deben aparecer como cambios"
    );
}

#[test]
fn busqueda_por_expresion_regular() {
    use crate::treeview::{SideTree, TreeRow};
    let mut app = super::App::new();
    app.tree_l = SideTree {
        rows: vec![
            TreeRow {
                rel: PathBuf::from("src/main.rs"),
                is_dir: false,
                size: 1,
                modified: None,
                depth: 0,
            },
            TreeRow {
                rel: PathBuf::from("docs/guia.md"),
                is_dir: false,
                size: 1,
                modified: None,
                depth: 0,
            },
            TreeRow {
                rel: PathBuf::from("src/lib.rs"),
                is_dir: false,
                size: 1,
                modified: None,
                depth: 0,
            },
        ],
        label: "izquierda".into(),
        ..Default::default()
    };
    // Patrón válido: solo los .rs de src.
    let (m, err) = app.search_matches("^src/.*\\.rs$", true, false);
    assert!(err.is_none());
    assert_eq!(m.len(), 2);
    // Patrón inválido: devuelve error y sin resultados.
    let (m2, err2) = app.search_matches("([", true, false);
    assert!(m2.is_empty());
    assert!(err2.is_some());
    // Literal sigue funcionando.
    let (m3, _) = app.search_matches("guia", false, false);
    assert_eq!(m3.len(), 1);
}
