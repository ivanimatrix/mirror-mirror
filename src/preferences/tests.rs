use super::*;
#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use super::*;

    #[test]
    fn las_preferencias_por_defecto_son_oscuras_y_usan_la_fuente_del_sistema() {
        let preferences = Preferences::default();
        assert!(preferences.dark);
        assert_eq!(preferences.theme_mode, ThemeMode::Dark);
        assert_eq!(preferences.density_mode, DensityMode::Balanced);
        assert_eq!(preferences.language, Language::Es);
        assert!(preferences.tree_font_path.is_none());
        assert_eq!(preferences.tree_font_size, 13.0);
        assert!(preferences.file_font_path.is_none());
        assert_eq!(preferences.file_font_size, 13.0);
    }

    #[test]
    fn las_preferencias_se_serializan_y_restauran() {
        let preferences = Preferences {
            dark: false,
            theme_mode: ThemeMode::Light,
            density_mode: DensityMode::Compact,
            language: Language::Fr,
            tree_font_path: Some("/ruta/fuente.ttf".into()),
            tree_font_name: Some("Fuente de prueba".into()),
            tree_font_index: 2,
            tree_font_size: 16.5,
            file_font_path: Some("/ruta/codigo.otf".into()),
            file_font_name: Some("Fuente de código".into()),
            file_font_index: 1,
            file_font_size: 15.0,
        };
        let json = serde_json::to_string(&preferences).expect("serializar preferencias");
        let restored: Preferences = serde_json::from_str(&json).expect("restaurar preferencias");
        assert!(!restored.dark);
        assert_eq!(restored.theme_mode, ThemeMode::Light);
        assert_eq!(restored.density_mode, DensityMode::Compact);
        assert_eq!(restored.language, Language::Fr);
        assert_eq!(restored.tree_font_path.as_deref(), Some("/ruta/fuente.ttf"));
        assert_eq!(restored.tree_font_name.as_deref(), Some("Fuente de prueba"));
        assert_eq!(restored.tree_font_index, 2);
        assert_eq!(restored.tree_font_size, 16.5);
        assert_eq!(restored.file_font_path.as_deref(), Some("/ruta/codigo.otf"));
        assert_eq!(restored.file_font_name.as_deref(), Some("Fuente de código"));
        assert_eq!(restored.file_font_index, 1);
        assert_eq!(restored.file_font_size, 15.0);
    }

    #[test]
    fn la_ventana_de_preferencias_se_dibuja() {
        let mut app = App::new();
        app.show_preferences = true;
        let ctx = egui::Context::default();
        crate::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |ctx| app.preferences_window(ctx));
        assert!(app.show_preferences);
    }

    #[test]
    fn la_seccion_comparar_carpetas_se_dibuja() {
        let mut app = App::new();
        app.show_preferences = true;
        app.preferences_section = 1;
        let ctx = egui::Context::default();
        crate::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |ctx| app.preferences_window(ctx));
        assert!(app.show_preferences);
    }

    #[test]
    fn cambiar_la_fuente_dentro_de_un_fotograma_no_cierra_la_aplicacion() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/ui-bold.ttf").to_string();
        let mut app = App::new();
        app.show_preferences = true;
        app.preferences_section = 1;
        let ctx = egui::Context::default();
        crate::install_fonts(&ctx);

        // El cambio se hace dentro del fotograma, como en la interfaz real. La
        // vista previa no debe usar todavía la familia nueva.
        let _ = ctx.run(Default::default(), |ctx| {
            app.apply_tree_font(ctx, Some(path.clone()), 0, Some("Prueba".into()));
            app.preferences_window(ctx);
        });
        assert!(app.fonts_pending);
        assert!(!app.tree_font_loaded);

        // En el siguiente fotograma egui ya aplicó las definiciones nuevas.
        let _ = ctx.run(Default::default(), |ctx| {
            app.activate_pending_fonts();
            app.preferences_window(ctx);
        });
        assert!(app.tree_font_loaded);
    }

    #[test]
    fn la_seccion_comparar_archivos_se_dibuja() {
        let mut app = App::new();
        app.show_preferences = true;
        app.preferences_section = 2;
        let ctx = egui::Context::default();
        crate::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |ctx| app.preferences_window(ctx));
        assert!(app.show_preferences);
    }
}
