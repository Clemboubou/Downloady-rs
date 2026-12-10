//! Logique pure de Downloady : types partagés, politique de codecs, plan de
//! compression, extraits, validation des entrées, classification des erreurs.
//!
//! Aucune entrée/sortie ici : tout est testable sans binaire ni disque.

pub mod compress;
pub mod errors;
pub mod fmt;
pub mod formats;
pub mod section;
pub mod settings;
pub mod types;
pub mod urls;
pub mod validation;

pub use types::*;
