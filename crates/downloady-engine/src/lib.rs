//! Moteur de Downloady : binaires externes, analyse, file d'attente, édition.
//!
//! L'interface ne parle qu'à [`Engine`] : appels asynchrones dans un sens,
//! [`EngineEvent`] diffusés dans l'autre.

pub mod binaries;
pub mod engine;
pub mod events;
pub mod ffmpeg;
pub mod h264;
pub mod http;
pub mod media;
pub mod process;
pub mod queue;
pub mod updater;
mod winjob;
pub mod ytdlp;

pub use engine::Engine;
pub use events::EngineEvent;
pub use process::{CancelToken, FakeRunner, FakeScript, Line, ProcessRunner, RealRunner};

