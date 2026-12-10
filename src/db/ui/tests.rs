//! Pruebas de la integración de bases de datos en la interfaz.

use super::apply::{apply_ddl, dry_run_ddl, ScriptViewer};
use super::schema::{build_tables, default_schema};
use super::state::{DbTab, TableStatus, UiMsg};
use super::*;

use crate::db::diff::{diff_schemas, DiffStats, SyncDirection};
use crate::db::model::{CanonicalType, Column, DbEngine, Index, SchemaMeta, Table, TableKind};
use crate::db::profile::DbProfile;
use crate::db::ui::conn_modal::{ConnModal, ConnTarget, ConnectionForm, Side};
use crate::db::ui::schema_view::SchemaMode;
use eframe::egui;
use sqlx::Row;
use std::collections::BTreeMap;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

fn draw_main(state: &mut DbUiState, ctx: &egui::Context, open: &mut bool) {
    egui::CentralPanel::default().show(ctx, |ui| {
        state.show_main(ui, open);
    });
    state.show_child_windows(ctx);
}

fn meta(names: &[&str]) -> SchemaMeta {
    let mut tables = BTreeMap::new();
    for name in names {
        tables.insert(
            (*name).to_string(),
            Table {
                name: (*name).to_string(),
                kind: TableKind::Table,
                columns: vec![Column {
                    name: "id".to_string(),
                    ordinal: 1,
                    data_type: CanonicalType::Int64,
                    nullable: false,
                    default: None,
                    primary_key_position: 1,
                }],
                indexes: BTreeMap::<String, Index>::new(),
                constraints: BTreeMap::new(),
                extras: crate::db::model::TableExtras::default(),
                definition: None,
            },
        );
    }
    SchemaMeta {
        engine: DbEngine::Sqlite,
        schema: "main".to_string(),
        tables,
    }
}

#[test]
fn construye_arbol_de_tablas_con_estados() {
    let left = meta(&["a", "b"]);
    let right = meta(&["b", "c"]);
    let diff = diff_schemas(&left, &right);
    let rows = build_tables(&left, &right, &diff);
    let status = |name: &str| {
        rows.iter()
            .find(|row| row.name == name)
            .map(|row| row.status)
    };
    assert_eq!(status("a"), Some(TableStatus::OnlyLeft));
    assert_eq!(status("b"), Some(TableStatus::Same));
    assert_eq!(status("c"), Some(TableStatus::OnlyRight));
}

#[test]
fn esquema_por_defecto_por_motor() {
    assert_eq!(
        default_schema(DbEngine::Postgres, &["public".into(), "otro".into()], ""),
        "public"
    );
    assert_eq!(
        default_schema(DbEngine::Sqlite, &["main".into()], ""),
        "main"
    );
    assert_eq!(
        default_schema(DbEngine::MySql, &["ventas".into(), "otra".into()], "ventas"),
        "ventas"
    );
}

#[test]
fn ventana_se_dibuja_sin_conexiones() {
    let mut state = DbUiState::with_profiles(Vec::new());
    let mut open = true;
    let ctx = egui::Context::default();
    let _ = ctx.run(Default::default(), |ctx| {
        draw_main(&mut state, ctx, &mut open);
    });
    assert!(open);
    assert!(!state.running);
}

fn sqlite_form(path: &std::path::Path) -> ConnectionForm {
    ConnectionForm {
        engine: DbEngine::Sqlite,
        path: path.display().to_string(),
        name: "prueba".to_string(),
        profile_id: format!("prueba-{}", path.display()),
        ..ConnectionForm::default()
    }
}

fn sqlite_file(dir: &std::path::Path, name: &str, sql: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime de prueba");
    runtime.block_on(async {
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("crear SQLite");
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string()))
            .execute(&pool)
            .await
            .expect("esquema de prueba");
        pool.close().await;
    });
    path
}

#[test]
fn la_comparacion_muestra_la_version_del_motor() {
    let dir = std::env::temp_dir().join(format!(
        "mirror-mirror-db-version-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("carpeta temporal");
    let left = sqlite_file(&dir, "left.sqlite", "CREATE TABLE a (id INTEGER);");
    let right = sqlite_file(&dir, "right.sqlite", "CREATE TABLE a (id INTEGER);");

    let ctx = egui::Context::default();
    let mut state = DbUiState::with_profiles(Vec::new());
    state.left.form = sqlite_form(&left);
    state.right.form = sqlite_form(&right);
    state.start_introspection(&ctx);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        state.poll(&ctx);
        if !state.running && state.schema.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        state.schema.is_some(),
        "la introspección no terminó: {}",
        state.status
    );
    for version in [&state.left.version, &state.right.version] {
        let version = version.as_deref().unwrap_or("");
        assert!(
            version.starts_with("SQLite "),
            "versión inesperada: {version:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn aplicar_ddl_sqlite_de_izquierda_a_derecha() {
    let dir = std::env::temp_dir().join(format!(
        "mirror-mirror-db-apply-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("carpeta temporal");
    let left = sqlite_file(
        &dir,
        "left.sqlite",
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT);",
    );
    let right = sqlite_file(
        &dir,
        "right.sqlite",
        "CREATE TABLE users (id INTEGER PRIMARY KEY);",
    );

    let ctx = egui::Context::default();
    let mut state = DbUiState::with_profiles(Vec::new());
    state.left.form = sqlite_form(&left);
    state.right.form = sqlite_form(&right);
    state.start_introspection(&ctx);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        state.poll(&ctx);
        if !state.running && state.schema.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        state.schema.is_some(),
        "la introspección no terminó: {}",
        state.status
    );
    assert!(state.left.introspector.is_some());
    assert!(state.right.introspector.is_some());
    assert_eq!(state.selected_table.as_deref(), Some("users"));
    state.prepare_apply(SyncDirection::LeftToRight);
    let _ = ctx.run(Default::default(), |ctx| {
        state.show_child_windows(ctx);
    });
    let prompt = state.apply_prompt.take().expect("prompt de aplicación");
    assert!(
        prompt.script.contains("ALTER TABLE"),
        "el script no contiene el ALTER exacto: {}",
        prompt.script
    );
    assert!(
        prompt.script.contains("ADD COLUMN"),
        "el script no añade la columna: {}",
        prompt.script
    );
    assert!(
        !prompt.script.contains("CREATE TABLE"),
        "con ambas tablas existentes no debe recrear la tabla: {}",
        prompt.script
    );
    assert!(prompt.show_sql);
    assert!(prompt.target_label.contains("SQLite"));

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime de prueba");
    runtime.block_on(async {
        dry_run_ddl(
            prompt.target.clone(),
            prompt.script.clone(),
            CancellationToken::new(),
        )
        .await
        .expect("dry run en SQLite");

        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&right)
            .read_only(true)
            .create_if_missing(false);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("abrir destino tras dry run");
        let rows = sqlx::query("PRAGMA table_info(users)")
            .fetch_all(&pool)
            .await
            .expect("leer columnas tras dry run");
        let names = rows
            .iter()
            .filter_map(|row| row.try_get::<String, _>("name").ok())
            .collect::<Vec<_>>();
        assert!(
            !names.iter().any(|name| name == "name"),
            "el dry run no debería guardar la columna: {names:?}"
        );
        pool.close().await;
    });

    runtime.block_on(async {
        apply_ddl(prompt.target, prompt.script, CancellationToken::new())
            .await
            .expect("aplicar DDL en SQLite");
    });

    runtime.block_on(async {
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&right)
            .read_only(true)
            .create_if_missing(false);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .expect("abrir destino");
        let rows = sqlx::query("PRAGMA table_info(users)")
            .fetch_all(&pool)
            .await
            .expect("leer columnas del destino");
        let names = rows
            .iter()
            .filter_map(|row| row.try_get::<String, _>("name").ok())
            .collect::<Vec<_>>();
        assert!(
            names.iter().any(|name| name == "name"),
            "la columna añadida no está en el destino: {names:?}"
        );
        pool.close().await;
    });
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn flujo_sqlite_completo_desde_la_ui() {
    let dir = std::env::temp_dir().join(format!(
        "mirror-mirror-db-ui-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("carpeta temporal");
    let left = sqlite_file(
        &dir,
        "left.sqlite",
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL); \
             INSERT INTO users VALUES (1, 'ana'), (2, 'luis'), (4, 'nuevo');",
    );
    let right = sqlite_file(
        &dir,
        "right.sqlite",
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL); \
             INSERT INTO users VALUES (1, 'ana'), (2, 'luis-mod'), (3, 'sobra');",
    );

    let ctx = egui::Context::default();
    let mut state = DbUiState::with_profiles(Vec::new());
    state.left.form = sqlite_form(&left);
    state.right.form = sqlite_form(&right);
    state.start_introspection(&ctx);

    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        state.poll(&ctx);
        if !state.running && state.schema.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        state.schema.is_some(),
        "la introspección no terminó: {}",
        state.status
    );
    assert!(state.left.introspector.is_some());
    assert!(state.right.introspector.is_some());
    assert_eq!(state.selected_table.as_deref(), Some("users"));
    let mut open = true;
    let _ = ctx.run(Default::default(), |ctx| {
        draw_main(&mut state, ctx, &mut open);
    });
    assert!(open);

    state.start_data_diff(&ctx);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline {
        state.poll(&ctx);
        if !state.running && state.grid.finished {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        state.grid.finished,
        "el data diff no terminó: {}",
        state.status
    );
    assert_eq!(state.grid.stats.identical_rows, 1);
    assert_eq!(state.grid.counts(), (1, 1, 1));
    let _ = ctx.run(Default::default(), |ctx| {
        draw_main(&mut state, ctx, &mut open);
    });

    state.generate_script(&ctx, true);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while std::time::Instant::now() < deadline && state.script.is_none() {
        state.poll(&ctx);
        std::thread::sleep(Duration::from_millis(20));
    }
    let script = state.script.as_ref().expect("script generado");
    assert!(script.text().contains("BEGIN;"));
    assert!(script.text().contains("COMMIT;"));
    assert!(script.text().contains("INSERT INTO"));
    assert!(script.text().contains("UPDATE"));
    assert!(script.text().contains("DELETE"));
    let _ = ctx.run(Default::default(), |ctx| {
        draw_main(&mut state, ctx, &mut open);
    });

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn administrador_de_conexiones_se_dibuja() {
    let mut profile = DbProfile::new("perfil-1", "Producción", DbEngine::Postgres);
    profile.host = "localhost".to_string();
    let mut state = DbUiState::with_profiles(vec![profile]);
    state.open_manager();
    let ctx = egui::Context::default();
    let _ = ctx.run(Default::default(), |ctx| {
        state.show_manager(ctx);
    });
    assert!(state.manager_open);
    assert_eq!(state.manager_selected, Some(0));

    state.open_new_connection();
    let _ = ctx.run(Default::default(), |ctx| {
        state.show_manager(ctx);
    });
    assert!(state
        .modal
        .as_ref()
        .is_some_and(|modal| modal.target == ConnTarget::Manager));

    state.manager_selected = Some(0);
    state.use_manager_profile(Side::Left);
    assert!(state.take_open_request());
    assert!(!state.manager_open);
    assert_eq!(state.left.form.engine, DbEngine::Postgres);
}

#[test]
fn click_en_la_lista_dentro_de_la_vista_principal() {
    let left = meta(&["a", "b"]);
    let right = meta(&["a", "b"]);
    let diff = diff_schemas(&left, &right);
    let mut state = DbUiState::with_profiles(Vec::new());
    state.left.tables = build_tables(&left, &right, &diff);
    state.left.meta = Some(left);
    state.right.meta = Some(right);
    state.selected_table = Some("a".to_string());
    state.load_schema_view();
    state.tab = DbTab::Schema;

    let ctx = egui::Context::default();
    let mut open = true;
    let base = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1200.0, 800.0),
        )),
        ..Default::default()
    };
    for _ in 0..3 {
        let _ = ctx.run(base(), |ctx| {
            draw_main(&mut state, ctx, &mut open);
        });
    }
    let position = state
        .row_rects
        .iter()
        .find(|(name, _)| name == "b")
        .map(|(_, rect)| rect.center())
        .expect("fila de la tabla b");
    let mut press = base();
    press.events.push(egui::Event::PointerMoved(position));
    press.events.push(egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::default(),
    });
    let _ = ctx.run(press, |ctx| {
        draw_main(&mut state, ctx, &mut open);
    });
    let mut release = base();
    release.events.push(egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    });
    let _ = ctx.run(release, |ctx| {
        draw_main(&mut state, ctx, &mut open);
    });

    assert_eq!(state.selected_table.as_deref(), Some("b"));
    assert!(open);
}

#[test]
fn click_en_la_lista_carga_el_ddl() {
    let left = meta(&["a", "b"]);
    let right = meta(&["a", "b"]);
    let diff = diff_schemas(&left, &right);
    let mut state = DbUiState::with_profiles(Vec::new());
    state.left.tables = build_tables(&left, &right, &diff);
    state.left.meta = Some(left);
    state.right.meta = Some(right);
    state.selected_table = Some("a".to_string());
    state.load_schema_view();

    let ctx = egui::Context::default();
    let base = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(320.0, 600.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run(base(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            state.tables_panel(ui);
        });
    });
    let position = state
        .row_rects
        .iter()
        .find(|(name, _)| name == "b")
        .map(|(_, rect)| rect.center())
        .expect("fila de la tabla b");

    let mut press = base();
    press.events.push(egui::Event::PointerMoved(position));
    press.events.push(egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::default(),
    });
    let _ = ctx.run(press, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            state.tables_panel(ui);
        });
    });

    let mut release = base();
    release.events.push(egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    });
    let _ = ctx.run(release, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            state.tables_panel(ui);
        });
    });

    assert_eq!(state.selected_table.as_deref(), Some("b"));
    assert!(state.schema.is_some());
}

#[test]
fn la_lista_de_tablas_tiene_desplazamiento_vertical() {
    let names = (0..40)
        .map(|index| format!("tabla_{index:02}"))
        .collect::<Vec<_>>();
    let names_ref = names.iter().map(String::as_str).collect::<Vec<_>>();
    let left = meta(&names_ref);
    let right = meta(&names_ref);
    let diff = diff_schemas(&left, &right);
    let mut state = DbUiState::with_profiles(Vec::new());
    state.left.tables = build_tables(&left, &right, &diff);
    state.left.meta = Some(left);
    state.right.meta = Some(right);
    state.selected_table = Some(names[0].clone());
    state.load_schema_view();

    let ctx = egui::Context::default();
    let base = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(900.0, 600.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run(base(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            state.schema_tab(ui);
        });
    });
    assert!(
        state.row_rects.iter().any(|(name, _)| name == &names[0]),
        "la primera tabla debería estar visible al inicio"
    );
    assert!(
        !state.row_rects.iter().any(|(name, _)| name == &names[30]),
        "la tabla 30 no debería estar visible al inicio"
    );

    let position = state
        .row_rects
        .iter()
        .find(|(name, _)| name == &names[0])
        .map(|(_, rect)| rect.center())
        .expect("primera tabla");
    for _ in 0..8 {
        let mut wheel = base();
        wheel.events.push(egui::Event::PointerMoved(position));
        wheel.events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, -10.0),
            modifiers: egui::Modifiers::default(),
        });
        let _ = ctx.run(wheel, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                state.schema_tab(ui);
            });
        });
    }
    let _ = ctx.run(base(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            state.schema_tab(ui);
        });
    });

    assert!(
        state.row_rects.iter().any(|(name, _)| name == &names[30]),
        "la lista de tablas no se desplazó verticalmente"
    );
}

#[test]
fn click_en_la_lista_dentro_del_panel_de_esquema() {
    let left = meta(&["a", "b"]);
    let right = meta(&["a", "b"]);
    let diff = diff_schemas(&left, &right);
    let mut state = DbUiState::with_profiles(Vec::new());
    state.left.tables = build_tables(&left, &right, &diff);
    state.left.meta = Some(left);
    state.right.meta = Some(right);
    state.selected_table = Some("a".to_string());
    state.load_schema_view();

    let ctx = egui::Context::default();
    let base = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(900.0, 600.0),
        )),
        ..Default::default()
    };
    let _ = ctx.run(base(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            state.schema_tab(ui);
        });
    });
    let position = state
        .row_rects
        .iter()
        .find(|(name, _)| name == "b")
        .map(|(_, rect)| rect.center())
        .expect("fila de la tabla b");

    let mut press = base();
    press.events.push(egui::Event::PointerMoved(position));
    press.events.push(egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::default(),
    });
    let _ = ctx.run(press, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            state.schema_tab(ui);
        });
    });
    let mut release = base();
    release.events.push(egui::Event::PointerButton {
        pos: position,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    });
    let _ = ctx.run(release, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            state.schema_tab(ui);
        });
    });

    assert_eq!(state.selected_table.as_deref(), Some("b"));
}

#[test]
fn carga_el_ddl_de_una_tabla_y_conserva_el_modo() {
    let mut state = DbUiState::with_profiles(Vec::new());
    state.left.meta = Some(meta(&["a", "b"]));
    state.right.meta = Some(meta(&["b", "c"]));
    state.schema_mode = SchemaMode::Unified;

    state.selected_table = Some("b".to_string());
    state.load_schema_view();
    let view = state.schema.as_ref().expect("vista de b");
    assert_eq!(view.mode(), SchemaMode::Unified);
    assert!(view.summary().contains("No hay diferencias"));

    state.selected_table = Some("a".to_string());
    state.load_schema_view();
    let view = state.schema.as_ref().expect("vista de a");
    assert_eq!(view.mode(), SchemaMode::Unified);
    assert!(view.summary().contains("solo a la izquierda"));

    state.selected_table = Some("c".to_string());
    state.load_schema_view();
    let view = state.schema.as_ref().expect("vista de c");
    assert_eq!(view.mode(), SchemaMode::Unified);
    assert!(view.summary().contains("solo a la derecha"));
}

#[test]
fn cancelar_descarta_resultados_obsoletos() {
    let mut state = DbUiState::with_profiles(Vec::new());
    state.running = true;
    state.data_task = Some(7);
    state.cancel_all();
    assert!(!state.running);
    assert!(state.data_task.is_none());

    // Un resultado tardío de la tarea cancelada no debe reactivar la UI.
    state.handle_message(UiMsg::DataFinished {
        task: 7,
        result: Ok(DiffStats::default()),
    });
    assert!(!state.running);
    assert!(!state.grid.finished);
}

#[test]
fn modal_de_conexion_se_dibuja() {
    let mut state = DbUiState::with_profiles(Vec::new());
    state.modal = Some(ConnModal::new(Side::Left, ConnectionForm::default()));
    let mut open = true;
    let ctx = egui::Context::default();
    for _ in 0..3 {
        let _ = ctx.run(Default::default(), |ctx| {
            draw_main(&mut state, ctx, &mut open);
        });
    }
    assert!(open);
    assert!(state.modal.is_some());
}

#[test]
fn visor_de_script_se_dibuja() {
    let file = super::apply::ScriptFile::for_tests(
        "BEGIN;\nCREATE TABLE t (id INT);\nCOMMIT;\n",
        (0..80)
            .map(|index| format!("advertencia de prueba {index}"))
            .collect(),
        1,
    );
    let mut viewer = ScriptViewer::new(file);
    let ctx = egui::Context::default();
    let _ = ctx.run(Default::default(), |ctx| {
        let action = viewer.show(ctx);
        assert!(!action.close);
    });
    assert!(viewer.line_count() >= 3);
}
