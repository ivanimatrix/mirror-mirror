use super::*;
impl App {
    // ───────────── Ventanas ─────────────

    /// Sonda el resultado de la prueba de conexión en segundo plano.
    pub fn poll_site_test(&mut self) {
        let Some(rx) = self.site_test_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(res) => {
                self.site_testing = false;
                self.site_test = Some(res);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.site_test_rx = Some(rx);
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.site_testing = false;
                self.site_test = Some(Err(crate::i18n::tr("la prueba de conexión se interrumpió").into()));
            }
        }
    }
}
