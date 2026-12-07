//! Integración de la comparación de bases de datos en la vista principal.
//!
//! La comparación de bases de datos sustituye a la vista de carpetas/archivos
//! en el panel central. Los diálogos de conexión y el visor de scripts siguen
//! siendo ventanas flotantes encima de la vista.

use crate::App;

impl App {
    /// Dibuja la comparación de bases de datos en el panel central.
    pub fn db_compare_view(&mut self, ui: &mut eframe::egui::Ui) {
        let mut active = self.db_compare_open;
        self.db_ui.show_main(ui, &mut active);
        self.db_compare_open = active;
    }

    /// Dibuja los diálogos flotantes de la comparación de bases de datos.
    pub fn db_compare_child_windows(&mut self, ctx: &eframe::egui::Context) {
        if self.db_compare_open {
            self.db_ui.show_child_windows(ctx);
        }
    }
}
