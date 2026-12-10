//! Icônes Lucide (police `lucide.ttf` du paquet `lucide-static`).

use iced::widget::{text, Text};
use iced::Font;

pub const FONT_BYTES: &[u8] = include_bytes!("../../../assets/lucide.ttf");
pub const FONT: Font = Font::with_name("lucide");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum I {
    Home,
    FolderDown,
    Download,
    Settings,
    Monitor,
    Sun,
    Moon,
    X,
    Paste,
    Search,
    Film,
    Music,
    ListPlus,
    Trash,
    Pause,
    Play,
    Retry,
    FolderOpen,
    Copy,
    Scissors,
    Shrink,
    More,
    Info,
    CircleCheck,
    CircleAlert,
    Minus,
    Square,
    External,
    FileUp,
    Check,
    Link,
    Refresh,
    FilePlus,
    Loader,
    History,
    Restore,
}

impl I {
    pub fn ch(self) -> char {
        let cp: u32 = match self {
            I::Home => 0xe0f5,
            I::FolderDown => 0xe332,
            I::Download => 0xe0b2,
            I::Settings => 0xe154,
            I::Monitor => 0xe11d,
            I::Sun => 0xe178,
            I::Moon => 0xe11e,
            I::X => 0xe1b2,
            I::Paste => 0xe3e8,
            I::Search => 0xe151,
            I::Film => 0xe0d0,
            I::Music => 0xe122,
            I::ListPlus => 0xe23f,
            I::Trash => 0xe18e,
            I::Pause => 0xe12e,
            I::Play => 0xe13c,
            I::Retry => 0xe149,
            I::FolderOpen => 0xe247,
            I::Copy => 0xe09e,
            I::Scissors => 0xe14e,
            I::Shrink => 0xe220,
            I::More => 0xe0b6,
            I::Info => 0xe0f9,
            I::CircleCheck => 0xe226,
            I::CircleAlert => 0xe077,
            I::Minus => 0xe11c,
            I::Square => 0xe167,
            I::External => 0xe0b9,
            I::FileUp => 0xe32a,
            I::Check => 0xe06c,
            I::Link => 0xe102,
            I::Refresh => 0xe145,
            I::FilePlus => 0xe0c9,
            I::Loader => 0xe109,
            I::History => 0xe1f5,
            I::Restore => 0xe09e,
        };
        char::from_u32(cp).unwrap_or('?')
    }
}

/// Icône de 16 px.
pub fn icon<'a>(i: I) -> Text<'a> {
    sized(i, 16.0_f32)
}

pub fn sized<'a>(i: I, size: impl Into<f32>) -> Text<'a> {
    let size: f32 = size.into();
    text(i.ch().to_string()).font(FONT).size(size).line_height(1.0)
}
