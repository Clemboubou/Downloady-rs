//! Intégration Windows : instance unique, protocole `downloady://`, barre des
//! tâches, zone de notification, notifications, Explorateur et corbeille.

pub mod deep_link;
pub mod notifier;
pub mod single_instance;
pub mod taskbar;

#[cfg(windows)]
pub mod shell;
#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod toast;
#[cfg(windows)]
mod wide;
