//! Fachada de biblioteca de `mirror-mirror`.
//!
//! Expone el módulo de comparación de bases de datos (`db`), su interfaz
//! gráfica (`db::ui`), la bóveda común de credenciales (`vault`), los perfiles
//! de conexión (`profiles`) y el resaltado de sintaxis compartido (`highlight`).

pub mod analysis;
pub mod cli;
pub mod db;
pub mod highlight;
pub mod icons;
pub mod profiles;
pub mod remote;
pub mod scan;
pub mod structured_diff;
pub mod vault;
pub mod workspace;
