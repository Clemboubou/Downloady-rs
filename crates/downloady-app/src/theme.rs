//! Charte visuelle : couleurs OKLCH de la version Electron, styles des widgets.

use iced::widget::{button, container, progress_bar, scrollable, text_input};
use iced::{border, Background, Border, Color, Shadow, Theme, Vector};
use once_cell::sync::Lazy;
use std::sync::atomic::{AtomicBool, Ordering};

/// OKLCH → sRGB (formules de Björn Ottosson).
pub fn oklch(l: f32, c: f32, h: f32) -> Color {
    let hr = h.to_radians();
    let (a, b) = (c * hr.cos(), c * hr.sin());
    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_346 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;
    let (l3, m3, s3) = (l_.powi(3), m_.powi(3), s_.powi(3));
    let r = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_94 * s3;
    let g = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_38 * s3;
    let bb = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;
    let gamma = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        if x <= 0.003_130_8 {
            12.92 * x
        } else {
            1.055 * x.powf(1.0 / 2.4) - 0.055
        }
    };
    Color::from_rgb(gamma(r), gamma(g), gamma(bb))
}

#[derive(Debug, Clone, Copy)]
pub struct Colors {
    pub background: Color,
    pub foreground: Color,
    pub muted: Color,
    pub muted_fg: Color,
    pub popover: Color,
    pub card: Color,
    pub border: Color,
    pub input: Color,
    pub primary: Color,
    pub primary_fg: Color,
    pub accent: Color,
    pub destructive: Color,
    pub destructive_fg: Color,
    pub ring: Color,
    pub success: Color,
    pub warning: Color,
    pub info: Color,
}

static LIGHT: Lazy<Colors> = Lazy::new(|| Colors {
    background: oklch(0.985, 0.003, 85.0),
    foreground: oklch(0.21, 0.006, 70.0),
    muted: oklch(0.955, 0.004, 85.0),
    muted_fg: oklch(0.46, 0.008, 70.0),
    popover: oklch(1.0, 0.0, 0.0),
    card: oklch(1.0, 0.0, 0.0),
    border: oklch(0.9, 0.005, 85.0),
    input: oklch(0.84, 0.006, 85.0),
    primary: oklch(0.8, 0.16, 78.0),
    primary_fg: oklch(0.22, 0.04, 70.0),
    accent: oklch(0.935, 0.005, 85.0),
    destructive: oklch(0.52, 0.19, 27.0),
    destructive_fg: oklch(0.985, 0.003, 85.0),
    ring: oklch(0.58, 0.14, 70.0),
    success: oklch(0.48, 0.12, 152.0),
    warning: oklch(0.5, 0.11, 70.0),
    info: oklch(0.46, 0.008, 70.0),
});

static DARK: Lazy<Colors> = Lazy::new(|| Colors {
    background: oklch(0.175, 0.004, 70.0),
    foreground: oklch(0.94, 0.004, 85.0),
    muted: oklch(0.235, 0.005, 70.0),
    muted_fg: oklch(0.71, 0.006, 80.0),
    popover: oklch(0.225, 0.005, 70.0),
    card: oklch(0.205, 0.004, 70.0),
    border: oklch(0.285, 0.005, 70.0),
    input: oklch(0.36, 0.006, 70.0),
    primary: oklch(0.82, 0.16, 80.0),
    primary_fg: oklch(0.2, 0.04, 70.0),
    accent: oklch(0.265, 0.005, 70.0),
    destructive: oklch(0.72, 0.16, 25.0),
    destructive_fg: oklch(0.18, 0.03, 25.0),
    ring: oklch(0.82, 0.16, 80.0),
    success: oklch(0.78, 0.14, 152.0),
    warning: oklch(0.82, 0.14, 80.0),
    info: oklch(0.71, 0.006, 80.0),
});

static IS_DARK: AtomicBool = AtomicBool::new(true);

pub fn set_dark(d: bool) {
    IS_DARK.store(d, Ordering::Relaxed);
}
pub fn is_dark() -> bool {
    IS_DARK.load(Ordering::Relaxed)
}

/// Palette courante.
pub fn c() -> &'static Colors {
    if is_dark() {
        &DARK
    } else {
        &LIGHT
    }
}

/// Thème iced dérivé de la palette (couleurs par défaut des widgets non stylés).
pub fn iced_theme() -> Theme {
    let p = c();
    Theme::custom(
        "Downloady".into(),
        iced::theme::Palette { background: p.background, text: p.foreground, primary: p.primary, success: p.success, danger: p.destructive },
    )
}

/// Le thème de Windows est-il sombre ? (réglage « Système »)
pub fn windows_prefers_dark() -> bool {
    downloady_win::toast::prefers_dark()
}

pub const R: f32 = 4.0;
pub const R_FLOAT: f32 = 8.0;

fn with_alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

pub fn shadow() -> Shadow {
    Shadow { color: Color { a: 0.2, ..Color::BLACK }, offset: Vector::new(0.0, 4.0), blur_radius: 12.0 }
}

// ── Boutons ──

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    Outline,
    Ghost,
    Destructive,
    Nav { active: bool },
    Segment { active: bool },
    Title,
    TitleClose,
    Link,
}

pub fn btn(kind: Btn) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_t, status| {
        let p = c();
        let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
        let disabled = status == button::Status::Disabled;
        let mut s = button::Style {
            background: None,
            text_color: p.foreground,
            border: border::rounded(R),
            shadow: Shadow::default(),
        };
        match kind {
            Btn::Primary => {
                s.background = Some(Background::Color(if hover { with_alpha(p.primary, 0.88) } else { p.primary }));
                s.text_color = p.primary_fg;
            }
            Btn::Outline => {
                s.background = Some(Background::Color(if hover { p.accent } else { Color::TRANSPARENT }));
                s.border = Border { color: p.input, width: 1.0, radius: R.into() };
            }
            Btn::Ghost => {
                s.background = hover.then_some(Background::Color(p.accent));
            }
            Btn::Destructive => {
                s.background = Some(Background::Color(if hover { with_alpha(p.destructive, 0.88) } else { p.destructive }));
                s.text_color = p.destructive_fg;
            }
            Btn::Nav { active } => {
                s.background = (active || hover).then_some(Background::Color(p.accent));
                s.text_color = if active { p.foreground } else { p.muted_fg };
            }
            Btn::Segment { active } => {
                s.background = Some(Background::Color(if active { p.background } else if hover { p.accent } else { Color::TRANSPARENT }));
                s.text_color = if active { p.foreground } else { p.muted_fg };
                if active {
                    s.border = Border { color: p.border, width: 1.0, radius: R.into() };
                }
            }
            Btn::Title => {
                s.background = hover.then_some(Background::Color(p.accent));
                s.border = border::rounded(0);
            }
            Btn::TitleClose => {
                s.background = hover.then_some(Background::Color(Color::from_rgb8(0xc4, 0x2b, 0x1c)));
                s.text_color = if hover { Color::WHITE } else { p.foreground };
                s.border = border::rounded(0);
            }
            Btn::Link => {
                s.text_color = if hover { p.foreground } else { p.ring };
            }
        }
        if disabled {
            s.text_color = with_alpha(s.text_color, 0.45);
            if let Some(Background::Color(b)) = s.background {
                s.background = Some(Background::Color(with_alpha(b, 0.5)));
            }
        }
        s
    }
}

// ── Conteneurs ──

pub fn content(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().background)),
        border: Border { radius: iced::border::Radius { top_left: 8.0, ..Default::default() }, width: 1.0, color: c().border },
        ..Default::default()
    }
}

pub fn chrome(_: &Theme) -> container::Style {
    container::Style { background: Some(Background::Color(c().muted)), text_color: Some(c().foreground), ..Default::default() }
}

pub fn card(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().card)),
        border: Border { color: c().border, width: 1.0, radius: R.into() },
        ..Default::default()
    }
}

pub fn segmented(_: &Theme) -> container::Style {
    container::Style { background: Some(Background::Color(c().muted)), border: border::rounded(R + 2.0), ..Default::default() }
}

pub fn floating(_: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(c().popover)),
        border: Border { color: c().border, width: 1.0, radius: R_FLOAT.into() },
        shadow: shadow(),
        text_color: Some(c().foreground),
    }
}

pub fn backdrop(_: &Theme) -> container::Style {
    container::Style { background: Some(Background::Color(Color { a: 0.5, ..Color::BLACK })), ..Default::default() }
}

pub fn toast(kind: ToastKind) -> impl Fn(&Theme) -> container::Style {
    move |t| {
        let mut s = floating(t);
        s.border = Border { color: kind.color(), width: 1.0, radius: R_FLOAT.into() };
        s
    }
}

pub fn badge(_: &Theme) -> container::Style {
    container::Style { background: Some(Background::Color(c().primary)), text_color: Some(c().primary_fg), border: border::rounded(9), ..Default::default() }
}

pub fn marker(_: &Theme) -> container::Style {
    container::Style { background: Some(Background::Color(c().primary)), border: border::rounded(2), ..Default::default() }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Info,
    Error,
}

impl ToastKind {
    pub fn color(self) -> Color {
        match self {
            ToastKind::Success => c().success,
            ToastKind::Info => c().info,
            ToastKind::Error => c().destructive,
        }
    }
}

// ── Champs, barres, défilement ──

pub fn input(invalid: bool) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_t, status| {
        let p = c();
        let focus = matches!(status, text_input::Status::Focused);
        text_input::Style {
            background: Background::Color(p.background),
            border: Border { color: if invalid { p.destructive } else if focus { p.ring } else { p.input }, width: if focus { 2.0 } else { 1.0 }, radius: R.into() },
            icon: p.muted_fg,
            placeholder: p.muted_fg,
            value: p.foreground,
            selection: with_alpha(p.primary, 0.4),
        }
    }
}

pub fn bar(kind: BarKind) -> impl Fn(&Theme) -> progress_bar::Style {
    move |_t| {
        let p = c();
        progress_bar::Style {
            background: Background::Color(p.muted),
            bar: Background::Color(match kind {
                BarKind::Normal => p.primary,
                BarKind::Paused => p.muted_fg,
                BarKind::Error => p.destructive,
            }),
            border: border::rounded(2),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarKind {
    Normal,
    Paused,
    Error,
}

pub fn scroll(t: &Theme, s: scrollable::Status) -> scrollable::Style {
    let mut st = scrollable::default(t, s);
    let p = c();
    for rail in [&mut st.vertical_rail, &mut st.horizontal_rail] {
        rail.background = None;
        rail.border = border::rounded(4);
        rail.scroller.color = with_alpha(p.muted_fg, 0.35);
        rail.scroller.border = border::rounded(4);
    }
    st
}

// ── Textes ──

pub fn muted(_: &Theme) -> iced::widget::text::Style {
    iced::widget::text::Style { color: Some(c().muted_fg) }
}
pub fn danger(_: &Theme) -> iced::widget::text::Style {
    iced::widget::text::Style { color: Some(c().destructive) }
}
pub fn success(_: &Theme) -> iced::widget::text::Style {
    iced::widget::text::Style { color: Some(c().success) }
}
pub fn warning(_: &Theme) -> iced::widget::text::Style {
    iced::widget::text::Style { color: Some(c().warning) }
}
pub fn primary_text(_: &Theme) -> iced::widget::text::Style {
    iced::widget::text::Style { color: Some(c().ring) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_oklch() {
        let w = oklch(1.0, 0.0, 0.0);
        assert!((w.r - 1.0).abs() < 0.01 && (w.g - 1.0).abs() < 0.01 && (w.b - 1.0).abs() < 0.01);
        let k = oklch(0.0, 0.0, 0.0);
        assert!(k.r < 0.01);
        let safran = oklch(0.8, 0.16, 78.0);
        assert!(safran.r > safran.g && safran.g > safran.b);
    }
}
