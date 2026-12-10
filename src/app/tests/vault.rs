#![allow(unused_imports)]
use super::super::*;
use super::common::*;
use crate::profiles::Profile;
use crate::scan::{Entry, Meta, Status};
use std::path::PathBuf;

fn sftp_site(name: &str) -> Profile {
    Profile {
        name: name.into(),
        kind: "sftp".into(),
        host: "example.com".into(),
        port: "22".into(),
        user: "ivan".into(),
        auth: "password".into(),
        remember_pw: true,
        group: "Producción".into(),
        color: Some("prod".into()),
        ..Profile::default()
    }
}

#[test]
fn el_gestor_unificado_lista_sitios_y_bases_de_datos() {
    let mut app = App::new();
    app.sites = vec![sftp_site("Web"), sftp_site("Respaldo")];
    app.db_ui = mirror_mirror::db::ui::DbUiState::with_profiles(Vec::new());
    app.vault_open = true;
    app.vault_search = "web".into();

    let ctx = egui::Context::default();
    ui_vault(&mut app, &ctx);

    assert!(app.vault_open);
    assert_eq!(app.sites.len(), 2);
}
