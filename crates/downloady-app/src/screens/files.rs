//! Mes fichiers : fichiers terminés, recherche, tri, conversion, découpe,
//! compression, suppression vers la corbeille.

use crate::app::{modal_layer, on_rt, App, Message, ProbeState};
use crate::i18n::{t, tf, tn};
use crate::icons::I;
use crate::screens::home::thumb_view;
use crate::theme::{self, BarKind, Btn, ToastKind};
use crate::widgets::{btn, btn_icon, h1, hspace, icon_btn, segments, small, tip_on, El};
use downloady_core::compress::{plan_compression, CompressSource};
use downloady_core::fmt::{format_bytes, format_duration, format_time, parse_time};
use downloady_core::formats::is_h264_codec;
use downloady_core::{ConvertTarget, DownloadItem, DownloadStatus, MediaProbe, TrimRequest};
use iced::widget::{button, column, container, progress_bar, row, text, text_input};
use iced::{Alignment, Length, Task};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Video,
    Audio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Date,
    Name,
    Size,
}

#[derive(Debug, Clone)]
pub enum Modal {
    Trim { id: String, start: String, end: String, fade_in: String, fade_out: String, error: Option<String> },
    Compress { id: String, value: String, gb: bool, error: Option<String> },
    Delete { id: String },
}

#[derive(Debug, Clone)]
pub enum Msg {
    Search(String),
    Filter(Filter),
    Sort(Sort),
    Reset,
    Info(String),
    Menu(String),
    Convert(String, ConvertTarget),
    OpenTrim(String),
    OpenCompress(String),
    OpenDelete(String),
    Field(u8, String),
    CompressUnit(bool),
    Submit,
    CloseModal,
    Started(Result<DownloadItem, String>, &'static str),
    Trashed(String, Result<(), String>),
    Remove(String),
    CancelJob(String),
    AddFile,
    FilePicked(Option<std::path::PathBuf>),
    Escape,
}

pub struct State {
    pub search: String,
    pub filter: Filter,
    pub sort: Sort,
    pub info: HashSet<String>,
    pub menu: Option<String>,
    pub modal: Option<Modal>,
    pub missing: HashSet<String>,
}

impl Default for State {
    fn default() -> Self {
        Self { search: String::new(), filter: Filter::All, sort: Sort::Date, info: HashSet::new(), menu: None, modal: None, missing: HashSet::new() }
    }
}

const AUDIO_EXT: [&str; 7] = ["mp3", "m4a", "wav", "opus", "ogg", "flac", "aac"];

fn is_audio(i: &DownloadItem) -> bool {
    let ext = downloady_core::fmt::real_ext(i.file_path.as_deref(), &i.ext);
    AUDIO_EXT.contains(&ext.as_str())
}

fn is_job(i: &DownloadItem) -> bool {
    matches!(i.action_type.as_str(), "convert" | "trim" | "compress") && i.status != DownloadStatus::Completed
}

fn size_of(app: &App, i: &DownloadItem) -> Option<u64> {
    match app.probes.get(&i.id) {
        Some(ProbeState::Done(Some(p))) if p.size_bytes.is_some() => p.size_bytes,
        _ => i.total_bytes,
    }
}

fn probe_of<'a>(app: &'a App, id: &str) -> Option<&'a MediaProbe> {
    match app.probes.get(id) {
        Some(ProbeState::Done(Some(p))) => Some(p),
        _ => None,
    }
}

pub fn on_open(app: &mut App) -> Task<Message> {
    app.items = app.engine.list();
    app.files.missing = app
        .items
        .iter()
        .filter(|i| i.status == DownloadStatus::Completed)
        .filter(|i| i.file_path.as_ref().map_or(true, |p| !std::path::Path::new(p).exists()))
        .map(|i| i.id.clone())
        .collect();
    Task::none()
}

fn validate_trim(dur: Option<f64>, start: &str, end: &str, fi: &str, fo: &str) -> Result<TrimRequest, String> {
    let s = if start.trim().is_empty() { Some(0.0) } else { parse_time(start) };
    let e = if end.trim().is_empty() { dur } else { parse_time(end) };
    let (Some(s), Some(e)) = (s, e) else { return Err(t("files.err_time")) };
    if let Some(d) = dur {
        if s >= d {
            return Err(t("files.err_start_over"));
        }
        if e > d + 0.5 {
            return Err(tf("files.err_end_over", &[("duration", &format_time(d))]));
        }
    }
    if e <= s {
        return Err(t("files.err_end_before"));
    }
    let num = |x: &str| if x.trim().is_empty() { Some(0.0) } else { x.trim().replace(',', ".").parse::<f64>().ok().filter(|v| *v >= 0.0 && v.is_finite()) };
    let (Some(a), Some(b)) = (num(fi), num(fo)) else { return Err(t("files.err_fade")) };
    if a + b > e - s {
        return Err(t("files.err_fade_long"));
    }
    Ok(TrimRequest { start: s, end: e, fade_in: a, fade_out: b })
}

fn compress_target(value: &str, gb: bool) -> Option<f64> {
    let v: f64 = value.trim().replace(',', ".").parse().ok()?;
    (v > 0.0 && v.is_finite()).then(|| v * if gb { 1e9 } else { 1e6 })
}

fn compress_source(p: &MediaProbe) -> Option<CompressSource> {
    Some(CompressSource { duration_sec: p.duration_sec?, width: p.width?, height: p.height?, fps: p.fps, has_audio: p.acodec.is_some() })
}

pub fn update(app: &mut App, m: Msg) -> Task<Message> {
    match m {
        Msg::Search(s) => app.files.search = s,
        Msg::Filter(f) => app.files.filter = f,
        Msg::Sort(s) => app.files.sort = s,
        Msg::Reset => {
            app.files.search.clear();
            app.files.filter = Filter::All;
        }
        Msg::Info(id) => {
            if !app.files.info.remove(&id) {
                app.files.info.insert(id.clone());
                return app.request_probe(&id);
            }
        }
        Msg::Menu(id) => {
            app.files.menu = if app.files.menu.as_deref() == Some(&id) { None } else { Some(id) };
        }
        Msg::Convert(id, target) => {
            app.files.menu = None;
            let e = app.engine.clone();
            return Task::perform(on_rt(&app.rt, async move { e.convert(&id, target).await }), |r| Message::Files(Msg::Started(r, "files.err_convert")));
        }
        Msg::OpenTrim(id) => {
            app.files.menu = None;
            app.files.modal = Some(Modal::Trim { id: id.clone(), start: String::new(), end: String::new(), fade_in: String::new(), fade_out: String::new(), error: None });
            return app.request_probe(&id);
        }
        Msg::OpenCompress(id) => {
            app.files.menu = None;
            app.files.modal = Some(Modal::Compress { id: id.clone(), value: "10".into(), gb: false, error: None });
            return app.request_probe(&id);
        }
        Msg::OpenDelete(id) => {
            app.files.menu = None;
            app.files.modal = Some(Modal::Delete { id });
        }
        Msg::Field(k, v) => match &mut app.files.modal {
            Some(Modal::Trim { start, end, fade_in, fade_out, error, .. }) => {
                *error = None;
                match k {
                    0 => *start = v,
                    1 => *end = v,
                    2 => *fade_in = v,
                    _ => *fade_out = v,
                }
            }
            Some(Modal::Compress { value, error, .. }) => {
                *error = None;
                *value = v;
            }
            _ => {}
        },
        Msg::CompressUnit(g) => {
            if let Some(Modal::Compress { gb, .. }) = &mut app.files.modal {
                *gb = g;
            }
        }
        Msg::Submit => match app.files.modal.clone() {
            Some(Modal::Trim { id, start, end, fade_in, fade_out, .. }) => {
                let dur = probe_of(app, &id).and_then(|p| p.duration_sec);
                match validate_trim(dur, &start, &end, &fade_in, &fade_out) {
                    Ok(req) => {
                        app.files.modal = None;
                        let e = app.engine.clone();
                        return Task::perform(on_rt(&app.rt, async move { e.trim(&id, &req).await }), |r| Message::Files(Msg::Started(r, "files.err_trim")));
                    }
                    Err(msg) => {
                        if let Some(Modal::Trim { error, .. }) = &mut app.files.modal {
                            *error = Some(msg);
                        }
                    }
                }
            }
            Some(Modal::Compress { id, value, gb, .. }) => {
                let target = compress_target(&value, gb);
                let probe = probe_of(app, &id).cloned();
                let err = match (target, probe.as_ref().and_then(compress_source)) {
                    (None, _) => Some(t("files.err_compress_size")),
                    (_, None) => Some(t("files.err_compress_probe")),
                    (Some(tb), Some(src)) => {
                        if probe.as_ref().and_then(|p| p.size_bytes).map_or(false, |s| tb >= s as f64) {
                            Some(t("files.err_compress_bigger"))
                        } else if tb < downloady_core::compress::COMPRESS_MIN_BYTES || plan_compression(&src, tb).is_none() {
                            Some(t("files.err_compress_small"))
                        } else {
                            None
                        }
                    }
                };
                match (err, target) {
                    (None, Some(tb)) => {
                        app.files.modal = None;
                        let e = app.engine.clone();
                        return Task::perform(on_rt(&app.rt, async move { e.compress(&id, tb).await }), |r| Message::Files(Msg::Started(r, "files.err_compress")));
                    }
                    (e, _) => {
                        if let Some(Modal::Compress { error, .. }) = &mut app.files.modal {
                            *error = Some(e.unwrap_or_else(|| t("files.err_compress")));
                        }
                    }
                }
            }
            Some(Modal::Delete { id }) => {
                app.files.modal = None;
                let Some(path) = app.item(&id).and_then(|i| i.file_path.clone()) else { return Task::none() };
                if !app.engine.knows_file_path(&path) {
                    app.toast(ToastKind::Error, t("files.err_delete"));
                    return Task::none();
                }
                let missing = !std::path::Path::new(&path).exists();
                if missing {
                    return update(app, Msg::Trashed(id, Ok(())));
                }
                return Task::perform(
                    on_rt(&app.rt, async move { tokio::task::spawn_blocking(move || downloady_win::shell::move_to_trash(std::path::Path::new(&path))).await.unwrap_or_else(|e| Err(e.to_string())) }),
                    move |r| Message::Files(Msg::Trashed(id.clone(), r)),
                );
            }
            None => {}
        },
        Msg::CloseModal => app.files.modal = None,
        Msg::Started(r, err_key) => {
            if let Err(e) = r {
                app.toast_full(ToastKind::Error, format!("{} : {e}", t(err_key)), true);
            }
        }
        Msg::Trashed(id, r) => match r {
            Ok(()) => {
                app.engine.forget(&id);
                app.toast(ToastKind::Success, t("files.toast_deleted"));
            }
            Err(e) => app.toast_full(ToastKind::Error, format!("{} : {e}", t("files.err_delete")), true),
        },
        Msg::Remove(id) => {
            app.files.menu = None;
            app.engine.forget(&id);
        }
        Msg::CancelJob(id) => app.engine.cancel(&id),
        Msg::AddFile => {
            return Task::perform(
                async { rfd::AsyncFileDialog::new().add_filter("Média", &["mp4", "mkv", "webm", "mov", "avi", "mp3", "m4a", "wav", "opus", "flac", "ogg"]).pick_file().await.map(|f| f.path().to_path_buf()) },
                |p| Message::Files(Msg::FilePicked(p)),
            )
        }
        Msg::FilePicked(p) => {
            if let Some(p) = p {
                return app.update(Message::FileDropped(p));
            }
        }
        Msg::Escape => {
            if app.files.modal.is_some() {
                app.files.modal = None;
            } else {
                app.files.menu = None;
            }
        }
    }
    Task::none()
}

fn job_view<'a>(i: &'a DownloadItem) -> El<'a> {
    let label = match i.action_type.as_str() {
        "convert" => t("files.job_convert"),
        "trim" => t("files.job_trim"),
        _ => t("files.job_compress"),
    };
    let failed = i.status == DownloadStatus::Error;
    let mut c = column![row![text(i.title.clone()).size(13).width(Length::Fill), small(if failed { t("files.job_failed") } else { format!("{label} · {:.0} %", i.progress) })].spacing(8)].spacing(6);
    if failed {
        if let Some(m) = &i.error_message {
            c = c.push(text(m.clone()).size(12).style(theme::danger));
        }
    } else {
        c = c.push(progress_bar(0.0..=100.0, i.progress as f32).height(4).style(theme::bar(BarKind::Normal)));
    }
    let action = if failed {
        icon_btn(I::X, t("files.job_dismiss"), Some(Message::Files(Msg::Remove(i.id.clone()))))
    } else {
        icon_btn(I::X, t("files.job_cancel"), Some(Message::Files(Msg::CancelJob(i.id.clone()))))
    };
    container(row![c.width(Length::Fill), action].spacing(8).align_y(Alignment::Center)).padding(10).style(theme::card).into()
}

fn details<'a>(app: &'a App, i: &'a DownloadItem) -> El<'a> {
    let p = match app.probes.get(&i.id) {
        None | Some(ProbeState::Loading) => return small(t("files.info_loading")).into(),
        Some(ProbeState::Done(None)) => return small(t("files.info_unavailable")).into(),
        Some(ProbeState::Done(Some(p))) => p,
    };
    let mut lines: Vec<(String, String)> = vec![];
    lines.push((t("files.info_duration"), format_duration(p.duration_sec)));
    lines.push((t("files.info_size"), format_bytes(p.size_bytes.map(|s| s as f64))));
    if let (Some(w), Some(h)) = (p.width, p.height) {
        let mut r = format!("{w}×{h}");
        if let Some(f) = p.fps {
            r.push_str(&format!(" · {}", tf("files.fps", &[("fps", &format!("{:.0}", f))])));
        }
        lines.push((t("files.info_resolution"), r));
    }
    if let Some(v) = &p.vcodec {
        lines.push((t("files.info_video"), v.clone()));
    }
    if let Some(a) = &p.acodec {
        lines.push((t("files.info_audio"), a.clone()));
    }
    if let Some(b) = p.bitrate_kbps {
        lines.push((t("files.info_bitrate"), format!("{b} kbit/s")));
    }
    let mut c = column![].spacing(2);
    for (k, v) in lines {
        c = c.push(row![small(k).width(120), text(v).size(12)]);
    }
    if i.url.starts_with("http") {
        c = c.push(row![small(t("files.source").replace("{{info}}", "")).width(120), button(text(i.url.clone()).size(12)).padding(0).style(theme::btn(Btn::Link)).on_press(Message::OpenUrl(i.url.clone()))]);
    }
    c.into()
}

fn file_view<'a>(app: &'a App, i: &'a DownloadItem) -> El<'a> {
    let missing = app.files.missing.contains(&i.id);
    let audio = is_audio(i);
    let ext = downloady_core::fmt::real_ext(i.file_path.as_deref(), &i.ext);
    let mut meta = vec![ext.to_uppercase()];
    if let Some(s) = size_of(app, i) {
        meta.push(format_bytes(Some(s as f64)));
    }
    let mut title_row = row![text(i.title.clone()).size(14)].spacing(8).align_y(Alignment::Center);
    if missing {
        title_row = title_row.push(tip_on(small(t("files.missing")).style(theme::danger), t("files.missing_title")));
    } else if let Some(p) = probe_of(app, &i.id) {
        if !audio && p.vcodec.is_some() && !is_h264_codec(p.vcodec.as_deref()) {
            let c = p.vcodec.clone().unwrap_or_default();
            title_row = title_row.push(tip_on(small(t("files.compat_no")).style(theme::warning), tf("files.compat_no_title", &[("codecs", &c)])));
        }
    }
    let mut info = column![title_row, small(meta.join(" · "))].spacing(4).width(Length::Fill);
    if app.files.info.contains(&i.id) {
        info = info.push(details(app, i));
    }
    let id = i.id.clone();
    let mut actions = row![].spacing(2).align_y(Alignment::Center);
    if let (Some(p), false) = (&i.file_path, missing) {
        actions = actions.push(icon_btn(I::Play, t("files.play"), Some(Message::OpenPath(p.clone()))));
        actions = actions.push(icon_btn(I::FolderOpen, t("files.show_in_folder"), Some(Message::ShowInFolder(p.clone()))));
        actions = actions.push(icon_btn(I::Info, if app.files.info.contains(&id) { t("files.info_hide") } else { t("files.info") }, Some(Message::Files(Msg::Info(id.clone())))));
    }
    actions = actions.push(icon_btn(I::More, t("files.more"), Some(Message::Files(Msg::Menu(id.clone())))));
    let fallback = if audio { I::Music } else { I::Film };
    let mut col = column![row![thumb_view(app, &i.thumbnail, 96.0, 54.0, fallback), info, actions].spacing(12).align_y(Alignment::Center)].spacing(10);
    if app.files.menu.as_deref() == Some(&id) {
        let mut menu = row![].spacing(4).align_y(Alignment::Center);
        if !missing {
            let targets: Vec<(ConvertTarget, &str)> = if audio {
                vec![(ConvertTarget::Mp3, "files.convert_hint_audio"), (ConvertTarget::M4a, "files.convert_hint_audio"), (ConvertTarget::Wav, "files.convert_hint_wav")]
            } else {
                vec![(ConvertTarget::Mp4, "files.convert_hint_video"), (ConvertTarget::Mp3, "files.convert_hint_audio"), (ConvertTarget::M4a, "files.convert_hint_audio"), (ConvertTarget::Wav, "files.convert_hint_wav")]
            };
            for (tg, hint) in targets {
                if tg.as_str() == ext {
                    continue;
                }
                let label = tf("files.convert_to", &[("format", &tg.as_str().to_uppercase())]);
                menu = menu.push(tip_on(btn(label, Btn::Outline, Some(Message::Files(Msg::Convert(id.clone(), tg)))), t(hint)));
            }
            menu = menu.push(btn_icon(I::Scissors, t("files.trim"), Btn::Outline, Some(Message::Files(Msg::OpenTrim(id.clone())))));
            if !audio {
                menu = menu.push(btn_icon(I::Shrink, t("files.compress"), Btn::Outline, Some(Message::Files(Msg::OpenCompress(id.clone())))));
            }
        }
        let mut menu2 = row![].spacing(4);
        if i.url.starts_with("http") {
            menu2 = menu2.push(btn_icon(I::Link, t("downloads.copy_url"), Btn::Ghost, Some(Message::Copy(i.url.clone()))));
        }
        menu2 = menu2.push(btn(t("files.remove_from_list"), Btn::Ghost, Some(Message::Files(Msg::Remove(id.clone())))));
        menu2 = menu2.push(btn_icon(I::Trash, t("files.delete"), Btn::Ghost, Some(Message::Files(Msg::OpenDelete(id.clone())))));
        col = col.push(menu.wrap());
        col = col.push(menu2);
    }
    container(col).padding(10).style(theme::card).into()
}

pub fn view(app: &App) -> El<'_> {
    let f = &app.files;
    let jobs: Vec<&DownloadItem> = app.items.iter().filter(|i| is_job(i)).collect();
    let all: Vec<&DownloadItem> = app.items.iter().filter(|i| i.status == DownloadStatus::Completed).collect();
    let q = f.search.to_lowercase();
    let mut list: Vec<&DownloadItem> = all
        .iter()
        .copied()
        .filter(|i| match f.filter {
            Filter::All => true,
            Filter::Audio => is_audio(i),
            Filter::Video => !is_audio(i),
        })
        .filter(|i| q.is_empty() || i.title.to_lowercase().contains(&q))
        .collect();
    match f.sort {
        Sort::Date => list.sort_by(|a, b| b.completed_at.unwrap_or(b.created_at).cmp(&a.completed_at.unwrap_or(a.created_at))),
        Sort::Name => list.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
        Sort::Size => list.sort_by(|a, b| size_of(app, b).unwrap_or(0).cmp(&size_of(app, a).unwrap_or(0))),
    }
    let head = row![
        column![h1(t("files.title")), small(tn("files.count", all.len()).to_string())].spacing(4),
        hspace(),
        btn_icon(I::FilePlus, t("files.compress_file"), Btn::Ghost, Some(Message::Files(Msg::AddFile))),
        btn_icon(I::FolderOpen, t("files.open_folder"), Btn::Ghost, Some(Message::OpenDownloadDir)),
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    let mut col = column![head].spacing(16);
    if !jobs.is_empty() {
        let mut j = column![text(t("files.jobs_title")).size(14)].spacing(8);
        for i in jobs {
            j = j.push(job_view(i));
        }
        col = col.push(j);
    }
    if all.is_empty() {
        col = col.push(container(column![crate::icons::sized(I::FolderDown, 32u16).style(theme::muted), small(t("files.empty_hint"))].spacing(12).align_x(Alignment::Center)).center_x(Length::Fill).padding(48));
        return col.into();
    }
    let mut search = text_input(&t("files.search"), &f.search).on_input(|s| Message::Files(Msg::Search(s))).padding([7, 12]).size(13).style(theme::input(false)).width(Length::Fill);
    search = search.icon(text_input::Icon { font: crate::icons::FONT, code_point: I::Search.ch(), size: Some(14.into()), spacing: 8.0, side: text_input::Side::Left });
    let tools = row![
        search,
        segments(vec![(t("files.filter_all"), Filter::All), (t("files.filter_video"), Filter::Video), (t("files.filter_audio"), Filter::Audio)], f.filter, |x| Message::Files(Msg::Filter(x)), true),
        segments(vec![(t("files.sort_date"), Sort::Date), (t("files.sort_name"), Sort::Name), (t("files.sort_size"), Sort::Size)], f.sort, |x| Message::Files(Msg::Sort(x)), true),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    col = col.push(tools);
    if list.is_empty() {
        col = col.push(container(column![small(t("files.no_result")), btn(t("files.reset_filters"), Btn::Outline, Some(Message::Files(Msg::Reset)))].spacing(8).align_x(Alignment::Center)).center_x(Length::Fill).padding(32));
        return col.into();
    }
    let mut rows = column![].spacing(8);
    for i in list {
        rows = rows.push(file_view(app, i));
    }
    col.push(rows).into()
}

/// Fenêtres modales (découpe, compression, suppression).
pub fn modal(app: &App) -> Option<El<'_>> {
    let m = app.files.modal.as_ref()?;
    let field = |label: String, value: &str, k: u8, w: f32| -> El {
        column![small(label), text_input(&t("files.trim_time_hint"), value).on_input(move |s| Message::Files(Msg::Field(k, s))).on_submit(Message::Files(Msg::Submit)).padding([6, 10]).size(13).style(theme::input(false)).width(w)]
            .spacing(4)
            .into()
    };
    let buttons = |label: String, kind: Btn| row![hspace(), btn(t("files.cancel"), Btn::Outline, Some(Message::Files(Msg::CloseModal))), btn(label, kind, Some(Message::Files(Msg::Submit)))].spacing(8);
    let body: El = match m {
        Modal::Trim { id, start, end, fade_in, fade_out, error } => {
            let dur = probe_of(app, id).and_then(|p| p.duration_sec);
            let mut c = column![text(t("files.trim_title")).size(16).font(crate::widgets::semibold())].spacing(14);
            if let Some(d) = dur {
                c = c.push(small(tf("files.trim_total", &[("duration", &format_time(d))])));
            }
            c = c.push(row![field(t("files.trim_start"), start, 0, 140.0), field(t("files.trim_end"), end, 1, 140.0)].spacing(12));
            c = c.push(row![field(t("files.trim_fade_in"), fade_in, 2, 140.0), field(t("files.trim_fade_out"), fade_out, 3, 140.0)].spacing(12));
            if let Ok(r) = validate_trim(dur, start, end, fade_in, fade_out) {
                c = c.push(small(tf("files.trim_length", &[("duration", &format_time(r.end - r.start))])));
            }
            if let Some(e) = error {
                c = c.push(text(e.clone()).size(12).style(theme::danger));
            }
            c.push(buttons(t("files.trim_run"), Btn::Primary)).into()
        }
        Modal::Compress { id, value, gb, error } => {
            let probe = probe_of(app, id);
            let mut c = column![text(t("files.compress")).size(16).font(crate::widgets::semibold())].spacing(14);
            if let Some(sz) = probe.and_then(|p| p.size_bytes) {
                c = c.push(small(format!("{} : {}", t("files.info_size"), format_bytes(Some(sz as f64)))));
            }
            c = c.push(
                column![
                    small(t("files.compress_target")),
                    row![
                        text_input("10", value).on_input(|s| Message::Files(Msg::Field(0, s))).on_submit(Message::Files(Msg::Submit)).padding([6, 10]).size(13).style(theme::input(error.is_some())).width(120),
                        segments(vec![(t("files.unit_mb"), false), (t("files.unit_gb"), true)], *gb, |g| Message::Files(Msg::CompressUnit(g)), true),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center)
                ]
                .spacing(4),
            );
            if let (Some(tb), Some(src)) = (compress_target(value, *gb), probe.and_then(compress_source)) {
                if let Some(plan) = plan_compression(&src, tb) {
                    let rate = format!("{:.1}", (plan.video_kbps + plan.audio_kbps) as f64 / 1000.0);
                    c = c.push(small(tf("files.compress_result", &[("height", &plan.height.to_string()), ("rate", &rate)])));
                }
            }
            c = c.push(small(t("files.compress_note")));
            if let Some(e) = error {
                c = c.push(text(e.clone()).size(12).style(theme::danger));
            }
            c.push(buttons(t("files.compress"), Btn::Primary)).into()
        }
        Modal::Delete { id } => {
            let title = app.item(id).map(|i| i.title.clone()).unwrap_or_default();
            column![
                text(t("files.delete_title")).size(16).font(crate::widgets::semibold()),
                text(title).size(13),
                small(t("files.delete_hint")),
                row![
                    hspace(),
                    btn(t("files.cancel"), Btn::Outline, Some(Message::Files(Msg::CloseModal))),
                    btn(t("files.remove_from_list"), Btn::Outline, Some(Message::Files(Msg::Remove(id.clone())))),
                    btn_icon(I::Trash, t("files.delete_confirm"), Btn::Destructive, Some(Message::Files(Msg::Submit))),
                ]
                .spacing(8),
            ]
            .spacing(12)
            .into()
        }
    };
    let card = container(body).padding(20).width(440).style(theme::floating);
    Some(modal_layer(card.into(), Message::Files(Msg::CloseModal)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoupe_validee() {
        assert!(validate_trim(Some(60.0), "0:10", "0:20", "", "").is_ok());
        assert!(validate_trim(Some(60.0), "0:20", "0:10", "", "").is_err());
        assert!(validate_trim(Some(60.0), "1:10", "", "", "").is_err());
        assert!(validate_trim(Some(60.0), "0:10", "0:12", "2", "2").is_err());
        let r = validate_trim(Some(60.0), "", "", "1", "1").unwrap();
        assert_eq!((r.start, r.end), (0.0, 60.0));
    }

    #[test]
    fn taille_visee() {
        assert_eq!(compress_target("10", false), Some(10e6));
        assert_eq!(compress_target("1,5", true), Some(1.5e9));
        assert_eq!(compress_target("x", false), None);
    }
}
