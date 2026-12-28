//! Fachada de biblioteca de `mirror-mirror`.
//!
//! Expone el módulo de comparación de bases de datos (`db`), su interfaz
//! gráfica (`db::ui`), la bóveda común de credenciales (`vault`), los perfiles
//! de conexión (`profiles`) y el resaltado de sintaxis compartido (`highlight`).

pub mod analysis;
pub mod cli;
pub mod db;
pub mod fsio;
pub mod gitinfo;
pub mod hex_diff;
pub mod highlight;
pub mod i18n;
pub mod icons;
pub mod image_diff;
pub mod profiles;
pub mod remote;
pub mod scan;
pub mod ssh;
pub mod structured_diff;
pub mod structured_extra;
pub mod ui;
pub mod vault;
pub mod workspace;
