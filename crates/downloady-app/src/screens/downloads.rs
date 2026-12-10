//! File de téléchargement : filtres, progression, actions par ligne.

use crate::app::{App, Message, Screen};
use crate::i18n::{t, tf};
use crate::icons::I;
use crate::screens::home::thumb_view;
use crate::theme::{self, BarKind, Btn};
use crate::widgets::{btn, btn_icon, h1, hspace, icon_btn, segments, small, El};
use downloady_core::fmt::{format_bytes, format_eta, format_speed};
use downloady_core::{DownloadItem, DownloadStatus};
use iced::widget::{column, container, progress_bar, row, text};
use iced::{Alignment, Length, Task};

const PAGE: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Active,
    Completed,
    Error,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Filter(Filter),
    Pause(String),
    Resume(String),
    Cancel(String),
    ConfirmCancel(bool),
    Retry(String),
    Remove(String),
    PauseAll,
    ResumeAll,
    RetryFailed,
    ClearCompleted,
    ShowMore,
    Escape,
}

pub struct State {
    pub filter: Filter,
    pub limit: usize,
    pub confirm: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self { filter: Filter::All, limit: PAGE, confirm: None }
    }
}

fn matches(f: Filter, i: &DownloadItem) -> bool {
    match f {
        Filter::All => true,
        Filter::Active => i.status.is_active(),
        Filter::Completed => i.status == DownloadStatus::Completed,
        Filter::Error => i.status == DownloadStatus::Error,
    }
}

pub fn update(app: &mut App, m: Msg) -> Task<Message> {
    let e = app.engine.clone();
    match m {
        Msg::Filter(f) => {
            app.downloads.filter = f;
            app.downloads.limit = PAGE;
        }
        Msg::Pause(id) => e.pause(&id),
        Msg::Resume(id) => e.resume(&id),
        Msg::Cancel(id) => {
            // Rien de reçu : annulation directe, sinon confirmation.
            let started = app.item(&id).map_or(false, |i| i.downloaded_bytes > 0);
            if started {
                app.downloads.confirm = Some(id);
            } else {
                e.cancel(&id);
            }
        }
        Msg::ConfirmCancel(yes) => {
            if let Some(id) = app.downloads.confirm.take() {
                if yes {
                    e.cancel(&id);
                }
            }
        }
        Msg::Retry(id) => e.retry(&id),
        Msg::Remove(id) => e.forget(&id),
        Msg::PauseAll => e.pause_all(),
        Msg::ResumeAll => e.resume_all(),
        Msg::RetryFailed => e.retry_failed(),
        Msg::ClearCompleted => e.clear_completed(),
        Msg::ShowMore => app.downloads.limit += PAGE,
        Msg::Escape => app.downloads.confirm = None,
    }
    Task::none()
}

fn status_label(s: DownloadStatus) -> String {
    t(&format!("downloads.status_{}", s.as_str()))
}

fn row_view<'a>(app: &'a App, i: &'a DownloadItem) -> El<'a> {
    let id = i.id.clone();
    let mut details: Vec<String> = vec![status_label(i.status)];
    match i.status {
        DownloadStatus::Downloading => {
            if let Some(tt) = i.total_bytes {
                details.push(tf("downloads.bytes_of", &[("done", &format_bytes(Some(i.downloaded_bytes as f64))), ("total", &format_bytes(Some(tt as f64)))]));
            }
            if i.speed.is_some() {
                details.push(format_speed(i.speed));
            }
            if i.eta.is_some() {
                details.push(tf("downloads.eta_left", &[("eta", &format_eta(i.eta))]));
            }
        }
        DownloadStatus::Completed => {
            if let Some(tt) = i.total_bytes {
                details.push(format_bytes(Some(tt as f64)));
            }
            details.push(i.ext.to_uppercase());
        }
        _ => {}
    }
    let mut info = column![text(i.title.clone()).size(14), small(details.join(" · "))].spacing(4).width(Length::Fill);
    if matches!(i.status, DownloadStatus::Downloading | DownloadStatus::Paused | DownloadStatus::Pending | DownloadStatus::Processing) {
        let kind = if i.status == DownloadStatus::Paused { BarKind::Paused } else { BarKind::Normal };
        info = info.push(progress_bar(0.0..=100.0, i.progress as f32).height(4).style(theme::bar(kind)));
    }
    if i.status == DownloadStatus::Error {
        let msg = i.error_message.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| t("downloads.error_unknown"));
        info = info.push(text(msg).size(12).style(theme::danger));
    }
    let mut actions = row![].spacing(2).align_y(Alignment::Center);
    match i.status {
        DownloadStatus::Downloading | DownloadStatus::Pending => {
            actions = actions.push(icon_btn(I::Pause, t("downloads.pause"), Some(Message::Downloads(Msg::Pause(id.clone())))));
            actions = actions.push(icon_btn(I::X, t("downloads.cancel"), Some(Message::Downloads(Msg::Cancel(id.clone())))));
        }
        DownloadStatus::Paused => {
            actions = actions.push(icon_btn(I::Play, t("downloads.resume"), Some(Message::Downloads(Msg::Resume(id.clone())))));
            actions = actions.push(icon_btn(I::X, t("downloads.cancel"), Some(Message::Downloads(Msg::Cancel(id.clone())))));
        }
        DownloadStatus::Processing => {
            actions = actions.push(icon_btn(I::X, t("downloads.cancel"), Some(Message::Downloads(Msg::Cancel(id.clone())))));
        }
        DownloadStatus::Completed => {
            if let Some(p) = &i.file_path {
                actions = actions.push(icon_btn(I::Play, t("downloads.open"), Some(Message::OpenPath(p.clone()))));
                actions = actions.push(icon_btn(I::FolderOpen, t("downloads.show_in_folder"), Some(Message::ShowInFolder(p.clone()))));
            }
            actions = actions.push(icon_btn(I::Trash, t("downloads.remove"), Some(Message::Downloads(Msg::Remove(id.clone())))));
        }
        DownloadStatus::Error => {
            actions = actions.push(icon_btn(I::Retry, t("downloads.retry"), Some(Message::Downloads(Msg::Retry(id.clone())))));
            if let Some(m) = &i.error_message {
                actions = actions.push(icon_btn(I::Copy, t("downloads.copy_error"), Some(Message::Copy(m.clone()))));
            }
            actions = actions.push(icon_btn(I::Trash, t("downloads.remove"), Some(Message::Downloads(Msg::Remove(id.clone())))));
        }
    }
    if i.url.starts_with("http") {
        actions = actions.push(icon_btn(I::Link, t("downloads.copy_url"), Some(Message::Copy(i.url.clone()))));
    }
    let fallback = if i.action_type == "audio" { I::Music } else { I::Film };
    container(row![thumb_view(app, &i.thumbnail, 96.0, 54.0, fallback), info, actions].spacing(12).align_y(Alignment::Center)).padding(10).style(theme::card).into()
}

pub fn view(app: &App) -> El<'_> {
    let d = &app.downloads;
    let running = app.items.iter().filter(|i| i.status == DownloadStatus::Downloading).count();
    let queued = app.items.iter().filter(|i| i.status == DownloadStatus::Pending).count();
    let paused = app.items.iter().filter(|i| i.status == DownloadStatus::Paused).count();
    let failed = app.items.iter().filter(|i| i.status == DownloadStatus::Error).count();
    let done = app.items.iter().filter(|i| i.status == DownloadStatus::Completed).count();
    let mut summary = vec![];
    if running > 0 {
        summary.push(tf("downloads.summary_running", &[("n", &running.to_string())]));
    }
    if queued > 0 {
        summary.push(tf("downloads.summary_queued", &[("n", &queued.to_string())]));
    }
    let head = row![
        column![h1(t("downloads.title")), small(summary.join(" · "))].spacing(4),
        hspace(),
        btn_icon(I::FolderOpen, t("downloads.open_dir"), Btn::Ghost, Some(Message::OpenDownloadDir)),
    ]
    .align_y(Alignment::Center);
    if app.items.is_empty() {
        return column![
            head,
            container(
                column![crate::icons::sized(I::Download, 32u16).style(theme::muted), text(t("downloads.empty_title")).size(15), btn(t("downloads.empty_action"), Btn::Primary, Some(Message::Nav(Screen::Home)))]
                    .spacing(12)
                    .align_x(Alignment::Center)
            )
            .center_x(Length::Fill)
            .padding(48),
        ]
        .spacing(20)
        .into();
    }
    let filters = segments(
        vec![
            (t("downloads.filter_all"), Filter::All),
            (t("downloads.filter_active"), Filter::Active),
            (t("downloads.filter_completed"), Filter::Completed),
            (t("downloads.filter_error"), Filter::Error),
        ],
        d.filter,
        |f| Message::Downloads(Msg::Filter(f)),
        true,
    );
    let mut bulk = row![].spacing(4);
    if running + queued > 0 {
        bulk = bulk.push(btn_icon(I::Pause, t("downloads.pause_all"), Btn::Ghost, Some(Message::Downloads(Msg::PauseAll))));
    }
    if paused > 0 {
        bulk = bulk.push(btn_icon(I::Play, t("downloads.resume_all"), Btn::Ghost, Some(Message::Downloads(Msg::ResumeAll))));
    }
    if failed > 0 {
        bulk = bulk.push(btn_icon(I::Retry, t("downloads.retry_failed"), Btn::Ghost, Some(Message::Downloads(Msg::RetryFailed))));
    }
    if done > 0 {
        bulk = bulk.push(btn_icon(I::Trash, t("downloads.clear_completed"), Btn::Ghost, Some(Message::Downloads(Msg::ClearCompleted))));
    }
    let mut col = column![head, row![filters, hspace(), bulk].align_y(Alignment::Center)].spacing(16);
    if let Some(id) = &d.confirm {
        let title = app.item(id).map(|i| i.title.clone()).unwrap_or_default();
        col = col.push(
            container(
                row![
                    column![text(title).size(13), small(t("downloads.confirm_text"))].spacing(2).width(Length::Fill),
                    btn(t("downloads.confirm_keep"), Btn::Outline, Some(Message::Downloads(Msg::ConfirmCancel(false)))),
                    btn(t("downloads.confirm_cancel"), Btn::Destructive, Some(Message::Downloads(Msg::ConfirmCancel(true)))),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding(12)
            .style(theme::card),
        );
    }
    let list: Vec<&DownloadItem> = app.items.iter().filter(|i| matches(d.filter, i)).collect();
    if list.is_empty() {
        col = col.push(container(small(t("downloads.filter_empty"))).center_x(Length::Fill).padding(32));
        return col.into();
    }
    let total = list.len();
    let mut rows = column![].spacing(8);
    for i in list.into_iter().take(d.limit) {
        rows = rows.push(row_view(app, i));
    }
    col = col.push(rows);
    if total > d.limit {
        col = col.push(container(btn(tf("downloads.show_more", &[("n", &(total - d.limit).to_string())]), Btn::Outline, Some(Message::Downloads(Msg::ShowMore)))).center_x(Length::Fill));
    }
    col.into()
}
