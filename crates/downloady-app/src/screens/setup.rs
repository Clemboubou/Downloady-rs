//! Premier lancement : téléchargement de yt-dlp et de ffmpeg.

use crate::app::{on_rt, App, Message};
use crate::i18n::t;
use crate::icons::{icon, I};
use crate::theme::{self, BarKind, Btn};
use crate::widgets::{btn, btn_icon, h1, small, El};
use downloady_core::{fmt::format_bytes, BinPhase, BinProgress};
use iced::widget::{column, container, progress_bar, row, text};
use iced::{Alignment, Length, Task};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum Msg {
    Install,
    Progress(BinProgress),
    Done(Result<(), String>),
}

#[derive(Default)]
pub struct State {
    pub running: bool,
    pub progress: HashMap<String, BinProgress>,
    pub error: Option<String>,
    pub last: Option<Instant>,
    pub slow: bool,
}

fn key(binary: &str) -> &'static str {
    if binary.contains("yt") {
        "yt-dlp"
    } else if binary.contains("deno") {
        "deno"
    } else {
        "ffmpeg"
    }
}

pub fn update(app: &mut App, m: Msg) -> Task<Message> {
    match m {
        Msg::Install => {
            if app.setup.running {
                return Task::none();
            }
            app.setup = State { running: true, last: Some(Instant::now()), ..Default::default() };
            let e = app.engine.clone();
            return Task::perform(on_rt(&app.rt, async move { e.ensure_binaries().await }), |r| Message::Setup(Msg::Done(r)));
        }
        Msg::Progress(p) => {
            let k = key(&p.binary);
            if k == "deno" {
                return Task::none();
            }
            app.setup.last = Some(Instant::now());
            app.setup.slow = false;
            app.setup.progress.insert(k.to_string(), p);
        }
        Msg::Done(r) => {
            app.setup.running = false;
            match r {
                Ok(()) if app.engine.bin.ready() => {
                    app.ready = true;
                    app.items = app.engine.list();
                    return app.background_start();
                }
                Ok(()) => app.setup.error = Some(t("setup.errorIncomplete")),
                Err(e) => {
                    app.engine.logger.error("setup", &e);
                    app.setup.error = Some(t("setup.error"));
                }
            }
        }
    }
    Task::none()
}

pub fn tick(app: &mut App) -> Task<Message> {
    if app.setup.running && app.setup.last.map_or(false, |l| l.elapsed() > Duration::from_secs(15)) {
        app.setup.slow = true;
    }
    Task::none()
}

fn line<'a>(name: String, p: Option<&BinProgress>, running: bool, failed: bool) -> El<'a> {
    let (status, frac): (String, f32) = match p {
        Some(p) => match p.phase {
            BinPhase::Done => (t("setup.done"), 1.0),
            BinPhase::Extract => (t("setup.extracting"), 1.0),
            BinPhase::Download => {
                let f = match (p.received, p.total) {
                    (Some(r), Some(tt)) if tt > 0 => r as f32 / tt as f32,
                    _ => 0.0,
                };
                let detail = match (p.received, p.total) {
                    (Some(r), Some(tt)) => format!("{} / {}", format_bytes(Some(r as f64)), format_bytes(Some(tt as f64))),
                    (Some(r), None) => format_bytes(Some(r as f64)),
                    _ => t("setup.downloading"),
                };
                (detail, f)
            }
        },
        None if failed => (t("setup.failed"), 0.0),
        None if running => (t("setup.waiting"), 0.0),
        None => (String::new(), 0.0),
    };
    let done = p.map_or(false, |p| p.phase == BinPhase::Done);
    column![
        row![
            text(name).size(14).width(Length::Fill),
            if done { Into::<El>::into(icon(I::Check).style(theme::success)) } else { small(status).into() }
        ]
        .align_y(Alignment::Center),
        progress_bar(0.0..=1.0, frac).height(6).style(theme::bar(if failed { BarKind::Error } else { BarKind::Normal })),
    ]
    .spacing(6)
    .into()
}

pub fn view(app: &App) -> El<'_> {
    let s = &app.setup;
    let failed = s.error.is_some();
    let mut col = column![
        h1(t("setup.title")),
        text(t("setup.intro")).size(14).style(theme::muted),
        line("yt-dlp".into(), s.progress.get("yt-dlp"), s.running, failed),
        line(t("setup.ffmpegName"), s.progress.get("ffmpeg"), s.running, failed),
    ]
    .spacing(16);
    if s.slow {
        col = col.push(small(t("setup.slow")));
    }
    if let Some(e) = &s.error {
        col = col.push(text(e.clone()).size(13).style(theme::danger));
    }
    let main = if failed { t("setup.retry") } else { t("setup.install") };
    col = col.push(
        row![
            btn_icon(I::Download, main, Btn::Primary, (!s.running).then_some(Message::Setup(Msg::Install))),
            btn(t("setup.logs"), Btn::Ghost, Some(Message::OpenLogs)),
        ]
        .spacing(8),
    );
    container(container(col).padding(32).width(480).style(theme::card)).center(Length::Fill).into()
}
