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
fn ui_carpetas_sin_archivos_visibles_se_ocultan() {
    use super::egui;
    use egui::Modifiers;

    let mut app = super::App::new();
    let both = || (Some(meta(0)), Some(meta(0)));
    let (l, r) = both();
    let mut excluido = entry(
        "oculta/excluido.txt",
        false,
        Some(meta(2)),
        Some(meta(3)),
        Status::Different,
    );
    excluido.excluded = true;
    app.entries = vec![
        entry("oculta", true, l.clone(), r.clone(), Status::Same),
        excluido,
        entry("solo_meta", true, l.clone(), r.clone(), Status::Same),
        entry("solo_meta/meta.txt", false, Some(meta(1)), Some(meta(1)), Status::MetaOnly),
        entry("real", true, l.clone(), r.clone(), Status::Same),
        entry("real/cambio.txt", false, Some(meta(2)), Some(meta(3)), Status::Different),
        entry("real/sub", true, l.clone(), r.clone(), Status::Same),
        entry("real/sub/otro.txt", false, Some(meta(4)), None, Status::LeftOnly),
        entry("vacia", true, l, r, Status::Same),
    ];
    app.only_diff = true;
    app.content_only = true;

    let ctx = egui::Context::default();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    assert_eq!(
        app.dbg.rows.len(),
        4,
        "solo deben verse real, su archivo y subcarpeta con diferencias de contenido"
    );

    // Sin «Solo contenido» los metadatos cuentan como diferencia, pero la
    // carpeta con el archivo excluido y la carpeta vacía siguen ocultas.
    app.content_only = false;
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    assert_eq!(app.dbg.rows.len(), 6);
}

#[test]
fn ui_carpetas_vacias_tras_exclusiones_se_ocultan_sin_filtros() {
    use super::egui;
    use egui::Modifiers;

    let mut app = super::App::new();
    let mut excluido = entry(
        "docs/a.txt",
        false,
        Some(meta(2)),
        Some(meta(3)),
        Status::Different,
    );
    excluido.excluded = true;
    app.entries = vec![
        entry("docs", true, Some(meta(0)), Some(meta(0)), Status::Same),
        excluido,
        entry("docs2", true, Some(meta(0)), Some(meta(0)), Status::Same),
        entry("docs2/b.txt", false, Some(meta(1)), Some(meta(1)), Status::Same),
        entry("vacia", true, Some(meta(0)), Some(meta(0)), Status::Same),
    ];

    let ctx = egui::Context::default();
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    assert_eq!(
        app.dbg.rows.len(),
        3,
        "docs queda vacía por la exclusión; docs2 y la carpeta vacía real se conservan"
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
fn sugerencias_de_carpeta_con_enter_relanzan_ambos_lados() {
    use super::egui;
    use crate::remote::Spec;
    use egui::{Event, Key, Modifiers};

    let base = tempfile::tempdir().expect("carpeta temporal");
    let l1 = base.path().join("l1");
    let l2 = base.path().join("l2");
    let r1 = base.path().join("r1");
    let r2 = base.path().join("r2");
    for d in [&l1, &l2, &r1, &r2] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(l1.join("a.txt"), "uno\n").unwrap();
    std::fs::write(r1.join("a.txt"), "uno\n").unwrap();
    std::fs::write(l2.join("b.txt"), "dos\n").unwrap();
    std::fs::write(r2.join("b.txt"), "tres\n").unwrap();
    // Archivo que no debe aparecer como sugerencia en el campo de carpetas.
    std::fs::write(base.path().join("l2-archivo.txt"), "x").unwrap();

    let mut app = super::App::new();
    app.autostart = false;
    app.cfg_l.path = l1.display().to_string();
    app.cfg_r.path = r1.display().to_string();
    app.spec_l = Some(Spec::Local(l1.clone()));
    app.spec_r = Some(Spec::Local(r1.clone()));
    app.entries = vec![entry(
        "a.txt",
        false,
        Some(Meta::default()),
        Some(Meta::default()),
        Status::Same,
    )];

    let ctx = egui::Context::default();
    super::install_fonts(&ctx);

    // Sustituye el texto del campo activo y confirma con Enter.
    let type_path = |app: &mut super::App, text: String| {
        let mods = Modifiers {
            command: true,
            ctrl: true,
            ..Default::default()
        };
        ui_render(
            app,
            &ctx,
            vec![Event::Key {
                key: Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: mods,
            }],
            mods,
            false,
        );
        ui_render(
            app,
            &ctx,
            vec![Event::Text(text)],
            Modifiers::default(),
            false,
        );
        // Un fotograma para pintar y autoseleccionar la sugerencia.
        ui_render(app, &ctx, vec![], Modifiers::default(), false);
        ui_render(
            app,
            &ctx,
            vec![Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::default(),
            }],
            Modifiers::default(),
            false,
        );
    };

    // Lado izquierdo.
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let field = app.dbg.path_l.expect("campo izquierdo");
    ui_click(&mut app, &ctx, field.center(), false, false, false);
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let prefix = format!("{}{}l2", base.path().display(), std::path::MAIN_SEPARATOR);
    type_path(&mut app, prefix);
    assert!(app.scanning, "Enter en sugerencia izquierda debe relanzar");
    assert!(
        app.pending
            .as_ref()
            .is_some_and(|(l, _)| l == &Spec::Local(l2.clone())),
        "debe comparar la carpeta sugerida izquierda"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.scanning && std::time::Instant::now() < deadline {
        app.poll(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.poll(&ctx);
    assert!(!app.scanning, "termina comparación izquierda: {}", app.msg);
    assert!(app
        .entries
        .iter()
        .any(|e| e.rel.as_path() == std::path::Path::new("b.txt")));

    // Lado derecho.
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let field = app.dbg.path_r.expect("campo derecho");
    ui_click(&mut app, &ctx, field.center(), false, false, false);
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let prefix = format!("{}{}r2", base.path().display(), std::path::MAIN_SEPARATOR);
    type_path(&mut app, prefix);
    assert!(app.scanning, "Enter en sugerencia derecha debe relanzar");
    assert!(
        app.pending
            .as_ref()
            .is_some_and(|(_, r)| r == &Spec::Local(r2.clone())),
        "debe comparar la carpeta sugerida derecha"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.scanning && std::time::Instant::now() < deadline {
        app.poll(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.poll(&ctx);
    assert!(!app.scanning, "termina comparación derecha: {}", app.msg);
    assert!(
        app.entries
            .iter()
            .any(|e| e.rel.as_path() == std::path::Path::new("b.txt")
                && e.status == Status::Different)
    );
}

#[test]
fn sugerencias_de_carpeta_con_click_relanzan_ambos_lados() {
    use super::egui;
    use crate::remote::Spec;
    use egui::{Event, Key, Modifiers};

    let base = tempfile::tempdir().expect("carpeta temporal");
    let l1 = base.path().join("l1");
    let l2 = base.path().join("l2");
    let r1 = base.path().join("r1");
    let r2 = base.path().join("r2");
    for d in [&l1, &l2, &r1, &r2] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(l1.join("a.txt"), "uno\n").unwrap();
    std::fs::write(r1.join("a.txt"), "uno\n").unwrap();
    std::fs::write(l2.join("b.txt"), "dos\n").unwrap();
    std::fs::write(r2.join("b.txt"), "tres\n").unwrap();
    // Un archivo con el mismo prefijo no debe ocupar una fila de sugerencias.
    std::fs::write(base.path().join("l2-archivo.txt"), "x").unwrap();

    let mut app = super::App::new();
    app.autostart = false;
    app.cfg_l.path = l1.display().to_string();
    app.cfg_r.path = r1.display().to_string();
    app.spec_l = Some(Spec::Local(l1.clone()));
    app.spec_r = Some(Spec::Local(r1.clone()));
    app.entries = vec![entry(
        "a.txt",
        false,
        Some(Meta::default()),
        Some(Meta::default()),
        Status::Same,
    )];

    let ctx = egui::Context::default();
    super::install_fonts(&ctx);

    let write_path = |app: &mut super::App, text: String| {
        let mods = Modifiers {
            command: true,
            ctrl: true,
            ..Default::default()
        };
        ui_render(
            app,
            &ctx,
            vec![Event::Key {
                key: Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: mods,
            }],
            mods,
            false,
        );
        ui_render(
            app,
            &ctx,
            vec![Event::Text(text)],
            Modifiers::default(),
            false,
        );
        // Pinta el desplegable y deja que el campo reciba el foco.
        ui_render(app, &ctx, vec![], Modifiers::default(), false);
        ui_render(app, &ctx, vec![], Modifiers::default(), false);
    };

    let click_first_suggestion = |app: &mut super::App, left: bool| {
        let rect = if left {
            app.dbg.path_l.expect("campo izquierdo")
        } else {
            app.dbg.path_r.expect("campo derecho")
        };
        // El desplegable se abre debajo del campo; la primera fila queda a
        // unos 18 px del borde inferior con la tipografía de pruebas.
        let pos = egui::pos2(rect.left() + 30.0, rect.bottom() + 18.0);
        ui_click(app, &ctx, pos, false, false, false);
    };
    let wait_scan = |app: &mut super::App| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.scanning && std::time::Instant::now() < deadline {
            app.poll(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.poll(&ctx);
    };

    // Lado izquierdo.
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let field = app.dbg.path_l.expect("campo izquierdo");
    ui_click(&mut app, &ctx, field.center(), false, false, false);
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    write_path(
        &mut app,
        format!("{}{}l2", base.path().display(), std::path::MAIN_SEPARATOR),
    );
    click_first_suggestion(&mut app, true);
    assert!(app.scanning, "clic en sugerencia izquierda debe relanzar");
    assert!(
        app.pending
            .as_ref()
            .is_some_and(|(l, _)| l == &Spec::Local(l2.clone())),
        "debe comparar la carpeta sugerida izquierda"
    );
    wait_scan(&mut app);
    assert!(!app.scanning, "termina comparación izquierda: {}", app.msg);

    // Lado derecho.
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let field = app.dbg.path_r.expect("campo derecho");
    ui_click(&mut app, &ctx, field.center(), false, false, false);
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    write_path(
        &mut app,
        format!("{}{}r2", base.path().display(), std::path::MAIN_SEPARATOR),
    );
    click_first_suggestion(&mut app, false);
    assert!(app.scanning, "clic en sugerencia derecha debe relanzar");
    assert!(
        app.pending
            .as_ref()
            .is_some_and(|(_, r)| r == &Spec::Local(r2.clone())),
        "debe comparar la carpeta sugerida derecha"
    );
    wait_scan(&mut app);
    assert!(!app.scanning, "termina comparación derecha: {}", app.msg);
    assert!(
        app.entries
            .iter()
            .any(|e| e.rel.as_path() == std::path::Path::new("b.txt")
                && e.status == Status::Different),
        "la tabla debe reflejar la nueva carpeta derecha"
    );
}

#[test]
fn barra_de_rutas_unica_y_ancha_en_todos_los_estados() {
    use super::egui;
    use egui::Modifiers;

    let mut app = super::App::new();
    app.cfg_l.path = "/home/usuario/proyectos/izquierda".into();
    app.cfg_r.path = "/home/usuario/proyectos/derecha".into();

    let ctx = egui::Context::default();
    // Sin comparación (el formulario aún muestra el modo árbol) la barra de
    // rutas es el único campo por panel y ocupa el ancho disponible.
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let l = app
        .dbg
        .path_l
        .expect("la barra de rutas debe estar visible sin comparación");
    let r = app
        .dbg
        .path_r
        .expect("la barra de rutas derecha debe estar visible sin comparación");
    assert!(
        l.width() > 380.0 && r.width() > 380.0,
        "los campos de ruta deben aprovechar el ancho de su panel (izq={}, der={})",
        l.width(),
        r.width()
    );
    assert!(
        l.right() < r.left(),
        "los campos de ruta izquierdo y derecho no deben solaparse"
    );

    // También sigue visible mientras se muestra el listado en modo árbol.
    app.tree_mode = true;
    ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    assert!(app.dbg.path_l.is_some());
    assert!(app.dbg.path_r.is_some());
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

#[test]
fn doble_clic_en_carpeta_del_arbol_lanza_comparacion_en_segundo_plano() {
    use super::egui;
    use crate::remote::Spec;
    use egui::Modifiers;

    let base = tempfile::tempdir().expect("carpeta temporal");
    let l = base.path().join("l");
    let r = base.path().join("r");
    std::fs::create_dir_all(l.join("sub")).unwrap();
    std::fs::create_dir_all(r.join("sub")).unwrap();
    std::fs::write(l.join("sub/a.txt"), b"uno").unwrap();
    std::fs::write(r.join("sub/a.txt"), b"dos").unwrap();

    let mut app = super::App::new();
    app.autostart = false;
    app.cfg_l.path = l.display().to_string();
    app.cfg_r.path = r.display().to_string();
    let ctx = egui::Context::default();
    super::install_fonts(&ctx);
    app.list_side(true, &ctx);
    app.list_side(false, &ctx);
    let wait = |app: &mut super::App, pred: &dyn Fn(&super::App) -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !pred(app) && std::time::Instant::now() < deadline {
            app.poll_trees();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        app.poll_trees();
    };
    wait(&mut app, &|a| {
        !a.tree_l.rows.is_empty() && !a.tree_r.rows.is_empty()
    });
    assert!(app.spec_l.is_none(), "todavía no hay comparación");
    super::common::ui_render(&mut app, &ctx, vec![], Modifiers::default(), false);
    let rows = app.dbg.rows.clone();
    assert!(!rows.is_empty());
    // Doble clic sobre la carpeta «sub» del panel izquierdo.
    super::common::ui_click(&mut app, &ctx, rows[0].center(), false, false, false);
    super::common::ui_click(&mut app, &ctx, rows[0].center(), false, false, false);
    assert!(
        app.scanning,
        "el doble clic debe lanzar la comparación en segundo plano"
    );
    assert!(
        app.pending
            .as_ref()
            .is_some_and(|(sl, sr)| *sl == Spec::Local(l.clone()) && *sr == Spec::Local(r.clone())),
        "debe comparar los dos orígenes configurados"
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while app.scanning && std::time::Instant::now() < deadline {
        app.poll(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.poll(&ctx);
    assert!(!app.scanning, "la comparación debe terminar: {}", app.msg);
    assert!(app
        .entries
        .iter()
        .any(|e| e.rel == PathBuf::from("sub/a.txt") && e.status == Status::Different));
}
