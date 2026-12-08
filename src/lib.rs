//! Fachada de biblioteca de `mirror-mirror`.
//!
//! Expone el módulo de comparación de bases de datos (`db`), su interfaz
//! gráfica (`db::ui`) y el resaltado de sintaxis compartido (`highlight`).

pub mod analysis;
pub mod db;
pub mod highlight;
pub mod icons;
pub mod remote;
pub mod scan;
