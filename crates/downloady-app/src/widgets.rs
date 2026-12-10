//! Petits assemblages de widgets réutilisés par tous les écrans.

use crate::app::Message;
use crate::icons::{icon, I};
use crate::theme::{self, Btn};
use iced::widget::{button, column, container, row, text, tooltip, Space};
use iced::{Alignment, Element, Length, Padding};

pub type El<'a> = Element<'a, Message>;

/// Bouton texte (32 px de haut).
pub fn btn<'a>(label: impl Into<String>, kind: Btn, msg: Option<Message>) -> button::Button<'a, Message> {
    button(container(text(label.into()).size(14)).center_y(Length::Fill))
        .height(32)
        .padding(Padding::from([0, 12]))
        .style(theme::btn(kind))
        .on_press_maybe(msg)
}

/// Bouton icône + texte.
pub fn btn_icon<'a>(i: I, label: impl Into<String>, kind: Btn, msg: Option<Message>) -> button::Button<'a, Message> {
    button(row![icon(i), text(label.into()).size(14)].spacing(6).align_y(Alignment::Center).height(Length::Fill))
        .height(32)
        .padding(Padding::from([0, 12]))
        .style(theme::btn(kind))
        .on_press_maybe(msg)
}

/// Bouton icône seul, avec infobulle.
pub fn icon_btn<'a>(i: I, tip: impl Into<String>, msg: Option<Message>) -> El<'a> {
    icon_btn_kind(i, tip, Btn::Ghost, msg)
}

pub fn icon_btn_kind<'a>(i: I, tip: impl Into<String>, kind: Btn, msg: Option<Message>) -> El<'a> {
    let b = button(container(icon(i)).center(Length::Fill)).width(32).height(32).padding(0).style(theme::btn(kind)).on_press_maybe(msg);
    tip_on(b, tip)
}

pub fn tip_on<'a>(content: impl Into<El<'a>>, tip: impl Into<String>) -> El<'a> {
    let t: String = tip.into();
    if t.is_empty() {
        return content.into();
    }
    tooltip(content, container(text(t).size(12)).padding([4, 8]).style(theme::floating), tooltip::Position::Bottom).gap(4).into()
}

/// Sélecteur segmenté.
pub fn segments<'a, T: Copy + PartialEq + 'static>(options: Vec<(String, T)>, selected: T, on: impl Fn(T) -> Message + 'a, enabled: bool) -> El<'a> {
    let mut r = row![].spacing(2);
    for (label, v) in options {
        let active = v == selected;
        r = r.push(
            button(container(text(label).size(13)).center_y(Length::Fill))
                .height(28)
                .padding(Padding::from([0, 10]))
                .style(theme::btn(Btn::Segment { active }))
                .on_press_maybe(enabled.then(|| on(v))),
        );
    }
    container(r).padding(2).style(theme::segmented).into()
}

/// Ligne de réglage : libellé + aide à gauche, contrôle à droite.
pub fn setting_row<'a>(label: String, hint: Option<String>, control: impl Into<El<'a>>) -> El<'a> {
    let mut left = column![text(label).size(14)].spacing(2);
    if let Some(h) = hint {
        left = left.push(text(h).size(12).style(theme::muted));
    }
    row![left.width(Length::Fill), control.into()].spacing(16).align_y(Alignment::Center).padding([10, 0]).into()
}

pub fn h1<'a>(s: impl Into<String>) -> El<'a> {
    text(s.into()).size(22).font(semibold()).into()
}

pub fn semibold() -> iced::Font {
    iced::Font { weight: iced::font::Weight::Semibold, ..iced::Font::with_name("Segoe UI") }
}

pub fn small<'a>(s: impl Into<String>) -> iced::widget::Text<'a> {
    text(s.into()).size(12).style(theme::muted)
}

pub fn hspace<'a>() -> El<'a> {
    Space::with_width(Length::Fill).into()
}

/// Vignette de repli (icône centrée dans un cadre).
pub fn placeholder<'a>(i: I, w: f32, h: f32) -> El<'a> {
    container(crate::icons::sized(i, (h * 0.45).min(28.0)).style(theme::muted)).center_x(w).center_y(h).style(theme::segmented).into()
}
