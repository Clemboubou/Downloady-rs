//! Accueil : un lien (analyse, format, extrait, playlist) ou en masse.

use crate::app::{on_rt, App, Message, Thumb};
use crate::i18n::{t, tf, tn};
use crate::icons::{icon, I};
use crate::recent::Recents;
use crate::screens::bulk;
use crate::theme::{self, Btn, ToastKind};
use crate::widgets::{btn, btn_icon, h1, hspace, icon_btn, placeholder, segments, small, El};
use downloady_core::formats::{build_audio_selector, build_video_selector, expected_ext, needs_h264_transcode, Prefer};
use downloady_core::fmt::{format_bytes, format_duration};
use downloady_core::section::{build_section, Section};
use downloady_core::{ActionType, DownloadItem, DownloadRequest, FormatKind, MediaInfo, MediaProfile};
use downloady_engine::CancelToken;
use iced::widget::{button, checkbox, column, container, image, pick_list, row, scrollable, text, text_input};
use iced::{Alignment, Length, Task};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Single,
    Bulk,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Url(String),
    Paste,
    Analyze,
    Analyzed(u64, Result<MediaInfo, String>),
    Cancel,
    Clear,
    Mode(Mode),
    Kind(ActionType),
    Height(HeightChoice),
    Sub(SubChoice),
    CutStart(String),
    CutEnd(String),
    Download,
    Added(Result<DownloadItem, String>),
    Recent(String),
    RecentClear,
    ToggleEntry(String),
    SelectAll(bool),
    DownloadPlaylist,
    PlaylistAdded(usize, usize),
    Escape,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeightChoice(pub Option<u32>);
impl std::fmt::Display for HeightChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(h) => write!(f, "{h}p"),
            None => f.write_str(&t("home.resolution_best")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubChoice(pub Option<String>, pub String);
impl std::fmt::Display for SubChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

pub struct State {
    pub mode: Mode,
    pub url: String,
    pub analyzing: bool,
    seq: u64,
    cancel: Option<CancelToken>,
    pub info: Option<MediaInfo>,
    pub error: Option<String>,
    pub kind: ActionType,
    pub height: Option<u32>,
    pub sub: Option<String>,
    pub cut_start: String,
    pub cut_end: String,
    pub selected: HashSet<String>,
    pub adding: Option<(usize, usize)>,
    pub recents: Recents,
}

impl State {
    pub fn new(recents: Recents) -> Self {
        Self {
            mode: Mode::Single,
            url: String::new(),
            analyzing: false,
            seq: 0,
            cancel: None,
            info: None,
            error: None,
            kind: ActionType::Video,
            height: None,
            sub: None,
            cut_start: String::new(),
            cut_end: String::new(),
            selected: HashSet::new(),
            adding: None,
            recents,
        }
    }
}

fn heights(info: &MediaInfo) -> Vec<u32> {
    let mut h: Vec<u32> = info.formats.iter().filter(|f| f.kind != FormatKind::Audio).filter_map(|f| f.height).filter(|h| *h >= 144).collect();
    h.sort_unstable_by(|a, b| b.cmp(a));
    h.dedup();
    h
}

/// Taille approximative : meilleure vidéo à cette hauteur + meilleur audio.
fn estimate(info: &MediaInfo, kind: ActionType, height: Option<u32>) -> Option<u64> {
    let size = |f: &downloady_core::MediaFormat| f.filesize.or_else(|| Some((f.tbr? * 125.0 * info.duration?) as u64));
    let audio = info.formats.iter().filter(|f| f.kind == FormatKind::Audio).filter_map(size).max();
    if kind == ActionType::Audio {
        return audio;
    }
    let video = info
        .formats
        .iter()
        .filter(|f| f.kind != FormatKind::Audio && height.map_or(true, |h| f.height.map_or(false, |fh| fh <= h)))
        .max_by_key(|f| (f.height.unwrap_or(0), size(f).unwrap_or(0)))
        .and_then(size)?;
    Some(video + audio.unwrap_or(0))
}

fn request(app: &App, url: &str, title: &str, thumbnail: Option<String>, section: Option<String>) -> DownloadRequest {
    let s = &app.settings;
    let h = &app.home;
    let format_selector = match h.kind {
        ActionType::Audio => build_audio_selector(s.media_profile, Prefer::Best),
        _ => build_video_selector(s.media_profile, h.height),
    };
    DownloadRequest {
        url: url.into(),
        title: title.into(),
        thumbnail,
        format_selector,
        ext: expected_ext(h.kind, s.media_profile, s.audio_format, s.video_container),
        action_type: h.kind,
        subtitle_lang: if h.kind == ActionType::Audio { None } else { h.sub.clone() },
        section,
        cookie_file: None,
        user_agent: None,
    }
}

pub fn update(app: &mut App, m: Msg) -> Task<Message> {
    match m {
        Msg::Url(u) => {
            app.home.url = u;
            app.home.error = None;
        }
        Msg::Paste => match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
            Ok(s) if !s.trim().is_empty() => {
                app.home.url = s.trim().to_string();
                return update(app, Msg::Analyze);
            }
            _ => app.toast(ToastKind::Info, t("home.clipboard_empty")),
        },
        Msg::Analyze => {
            let Some(url) = downloady_core::urls::normalize_url(&app.home.url) else {
                app.home.error = Some(t("home.url_invalid"));
                return Task::none();
            };
            if let Some(c) = app.home.cancel.take() {
                c.cancel();
            }
            let h = &mut app.home;
            h.url = url.clone();
            h.analyzing = true;
            h.error = None;
            h.info = None;
            h.seq += 1;
            let seq = h.seq;
            let tok = CancelToken::new();
            h.cancel = Some(tok.clone());
            let e = app.engine.clone();
            return Task::perform(on_rt(&app.rt, async move { e.analyze(&url, Some(&tok)).await.map_err(|e| e.message) }), move |r| {
                Message::Home(Msg::Analyzed(seq, r))
            });
        }
        Msg::Analyzed(seq, r) => {
            if seq != app.home.seq {
                return Task::none();
            }
            let h = &mut app.home;
            h.analyzing = false;
            h.cancel = None;
            match r {
                Ok(info) => {
                    h.recents.push(&h.url.clone(), &info.title);
                    h.height = None;
                    h.sub = None;
                    h.cut_start.clear();
                    h.cut_end.clear();
                    h.selected = info.entries.iter().map(|e| e.url.clone()).collect();
                    let th = info.thumbnail.clone();
                    h.info = Some(info);
                    return app.fetch_thumb(&th);
                }
                Err(e) if e.is_empty() => {}
                Err(e) => h.error = Some(e),
            }
        }
        Msg::Cancel => {
            if let Some(c) = app.home.cancel.take() {
                c.cancel();
            }
            app.home.seq += 1;
            app.home.analyzing = false;
        }
        Msg::Clear | Msg::Escape => {
            if app.home.analyzing {
                return update(app, Msg::Cancel);
            }
            app.home.info = None;
            app.home.error = None;
            app.home.url.clear();
        }
        Msg::Mode(m) => app.home.mode = m,
        Msg::Kind(k) => app.home.kind = k,
        Msg::Height(h) => app.home.height = h.0,
        Msg::Sub(s) => app.home.sub = s.0,
        Msg::CutStart(s) => app.home.cut_start = s,
        Msg::CutEnd(s) => app.home.cut_end = s,
        Msg::Download => {
            let Some(info) = app.home.info.clone() else { return Task::none() };
            let section = match build_section(&app.home.cut_start, &app.home.cut_end, info.duration) {
                Section::Whole => None,
                Section::Range(r) => Some(r),
                Section::Invalid => {
                    app.toast(ToastKind::Error, t("home.section_invalid"));
                    return Task::none();
                }
            };
            let req = request(app, &info.webpage_url, &info.title, info.thumbnail.clone(), section);
            let e = app.engine.clone();
            return Task::perform(on_rt(&app.rt, async move { e.add(&req).await }), |r| Message::Home(Msg::Added(r)));
        }
        Msg::Added(r) => match r {
            Ok(i) => {
                app.toast(ToastKind::Success, tf("home.added_toast", &[("title", &i.title)]));
                app.home.info = None;
                app.home.url.clear();
            }
            Err(e) => app.toast_full(ToastKind::Error, tf("home.download_failed", &[("message", &e)]), true),
        },
        Msg::Recent(u) => {
            app.home.url = u;
            return update(app, Msg::Analyze);
        }
        Msg::RecentClear => app.home.recents.clear(),
        Msg::ToggleEntry(u) => {
            if !app.home.selected.remove(&u) {
                app.home.selected.insert(u);
            }
        }
        Msg::SelectAll(all) => {
            app.home.selected = if all { app.home.info.as_ref().map(|i| i.entries.iter().map(|e| e.url.clone()).collect()).unwrap_or_default() } else { HashSet::new() };
        }
        Msg::DownloadPlaylist => {
            let Some(info) = app.home.info.clone() else { return Task::none() };
            let reqs: Vec<DownloadRequest> =
                info.entries.iter().filter(|e| app.home.selected.contains(&e.url)).map(|e| request(app, &e.url, &e.title, None, None)).collect();
            if reqs.is_empty() {
                return Task::none();
            }
            app.home.adding = Some((0, reqs.len()));
            let e = app.engine.clone();
            return Task::perform(
                on_rt(&app.rt, async move {
                    let (mut ok, mut ko) = (0, 0);
                    for r in &reqs {
                        match e.add(r).await {
                            Ok(_) => ok += 1,
                            Err(_) => ko += 1,
                        }
                    }
                    (ok, ko)
                }),
                |(ok, ko)| Message::Home(Msg::PlaylistAdded(ok, ko)),
            );
        }
        Msg::PlaylistAdded(ok, ko) => {
            app.home.adding = None;
            if ok > 0 {
                app.toast(ToastKind::Success, tn("home.added_many", ok).to_string());
                app.home.info = None;
                app.home.url.clear();
            }
            if ko > 0 {
                app.toast(ToastKind::Error, tn("home.failed_many", ko).to_string());
            }
        }
    }
    Task::none()
}

pub fn thumb_view<'a>(app: &'a App, url: &Option<String>, w: f32, h: f32, fallback: I) -> El<'a> {
    match url.as_ref().and_then(|u| app.thumbs.get(u)) {
        Some(Thumb::Ready(hd)) => container(image(hd.clone()).width(w).height(h).content_fit(iced::ContentFit::Cover)).width(w).height(h).clip(true).into(),
        _ => placeholder(fallback, w, h),
    }
}

pub fn view(app: &App) -> El<'_> {
    let h = &app.home;
    let mode = segments(vec![(t("home.mode_single"), Mode::Single), (t("home.mode_bulk"), Mode::Bulk)], h.mode, |m| Message::Home(Msg::Mode(m)), true);
    let head = row![h1(t("home.title")), hspace(), mode].align_y(Alignment::Center);
    if h.mode == Mode::Bulk {
        return column![head, bulk::view(app)].spacing(20).into();
    }
    let input = text_input(&t("home.url_placeholder"), &h.url)
        .on_input(|s| Message::Home(Msg::Url(s)))
        .on_submit(Message::Home(Msg::Analyze))
        .on_paste(|s| Message::Home(Msg::Url(s)))
        .padding([8, 12])
        .size(14)
        .style(theme::input(h.error.is_some() && h.info.is_none() && !h.analyzing));
    let mut bar = row![input.width(Length::Fill)].spacing(8).align_y(Alignment::Center);
    if !h.url.is_empty() {
        bar = bar.push(icon_btn(I::X, t("home.clear"), Some(Message::Home(Msg::Clear))));
    }
    bar = bar.push(btn_icon(I::Paste, t("home.paste"), Btn::Outline, Some(Message::Home(Msg::Paste))));
    bar = if h.analyzing {
        bar.push(btn(t("home.cancel"), Btn::Outline, Some(Message::Home(Msg::Cancel))))
    } else {
        bar.push(btn_icon(I::Search, t("home.analyze"), Btn::Primary, (!h.url.trim().is_empty()).then_some(Message::Home(Msg::Analyze))))
    };
    let mut col = column![head, bar].spacing(20);

    if h.analyzing {
        col = col.push(row![icon(I::Loader).style(theme::muted), small(t("home.analyzing"))].spacing(8).align_y(Alignment::Center));
    } else if let Some(e) = &h.error {
        col = col.push(
            container(
                row![
                    icon(I::CircleAlert).style(theme::danger),
                    column![text(t("home.error_title")).size(14), small(e.clone())].spacing(2).width(Length::Fill),
                    btn(t("home.retry"), Btn::Outline, Some(Message::Home(Msg::Analyze))),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .padding(16)
            .style(theme::card),
        );
    } else if let Some(info) = &h.info {
        col = col.push(if info.is_playlist { playlist_card(app, info) } else { media_card(app, info) });
    }

    if h.info.is_none() && !h.analyzing && !h.recents.list.is_empty() {
        let mut list = column![row![text(t("home.recent")).size(14), hspace(), button(small(t("home.recent_clear"))).style(theme::btn(Btn::Ghost)).on_press(Message::Home(Msg::RecentClear))]
            .align_y(Alignment::Center)]
        .spacing(4);
        for r in &h.recents.list {
            list = list.push(
                button(row![icon(I::History).style(theme::muted), text(r.title.clone()).size(13).width(Length::Fill), small(downloady_core::urls::host_of(&r.url))].spacing(10).align_y(Alignment::Center))
                    .width(Length::Fill)
                    .padding([8, 10])
                    .style(theme::btn(Btn::Ghost))
                    .on_press(Message::Home(Msg::Recent(r.url.clone()))),
            );
        }
        col = col.push(list);
    }
    col.into()
}

fn kind_and_quality<'a>(app: &'a App, info: &MediaInfo) -> El<'a> {
    let h = &app.home;
    let kinds = segments(vec![(t("home.video"), ActionType::Video), (t("home.audio"), ActionType::Audio)], h.kind, |k| Message::Home(Msg::Kind(k)), true);
    let mut r = row![column![small(t("home.format_label")), kinds].spacing(4)].spacing(16).align_y(Alignment::End);
    if h.kind != ActionType::Audio {
        let mut opts = vec![HeightChoice(None)];
        opts.extend(heights(info).into_iter().map(|x| HeightChoice(Some(x))));
        if opts.len() > 1 || info.is_playlist {
            if info.is_playlist {
                for x in [2160, 1440, 1080, 720, 480] {
                    if !opts.contains(&HeightChoice(Some(x))) {
                        opts.push(HeightChoice(Some(x)));
                    }
                }
            }
            r = r.push(column![small(t("home.resolution")), pick_list(opts, Some(HeightChoice(h.height)), |c| Message::Home(Msg::Height(c))).text_size(13)].spacing(4));
        }
        if !info.subtitles.is_empty() {
            let mut subs = vec![SubChoice(None, t("home.subtitles_none"))];
            for s in &info.subtitles {
                let label = if s.auto { tf("home.subtitles_auto", &[("name", &s.name)]) } else { s.name.clone() };
                subs.push(SubChoice(Some(s.lang.clone()), label));
            }
            let cur = subs.iter().find(|s| s.0 == h.sub).cloned();
            r = r.push(column![small(t("home.subtitles")), pick_list(subs, cur, |c| Message::Home(Msg::Sub(c))).text_size(13)].spacing(4));
        }
    }
    r.into()
}

fn media_card<'a>(app: &'a App, info: &'a MediaInfo) -> El<'a> {
    let h = &app.home;
    let mut meta = vec![];
    if let Some(u) = &info.uploader {
        meta.push(u.clone());
    }
    if info.duration.is_some() {
        meta.push(format_duration(info.duration));
    }
    if let Some(sz) = estimate(info, h.kind, h.height) {
        meta.push(tf("home.size_estimate", &[("size", &format_bytes(Some(sz as f64)))]));
    }
    let top = row![
        thumb_view(app, &info.thumbnail, 192.0, 108.0, I::Film),
        column![text(info.title.clone()).size(16).font(crate::widgets::semibold()), small(meta.join(" · "))].spacing(6).width(Length::Fill),
    ]
    .spacing(16);
    let cut = column![
        small(t("home.cut")),
        row![
            text_input(&t("home.cut_start"), &h.cut_start).on_input(|s| Message::Home(Msg::CutStart(s))).width(110).padding([6, 10]).size(13).style(theme::input(false)),
            small(t("home.cut_to")),
            text_input(&t("home.cut_end"), &h.cut_end).on_input(|s| Message::Home(Msg::CutEnd(s))).width(110).padding([6, 10]).size(13).style(theme::input(false)),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        small(t("home.cut_hint")),
    ]
    .spacing(4);
    let mut col = column![top, kind_and_quality(app, info), cut].spacing(16);
    let profile = app.settings.media_profile;
    if h.kind != ActionType::Audio && needs_h264_transcode(profile, h.height.or_else(|| heights(info).first().copied())) {
        col = col.push(small(t("home.transcode_note")));
    }
    col = col.push(small(if profile == MediaProfile::Max { t("home.profile_max") } else { t("home.profile_compatible") }));
    let label = if h.kind == ActionType::Audio { t("home.download_audio") } else { t("home.download_video") };
    col = col.push(row![hspace(), btn_icon(I::Download, label, Btn::Primary, Some(Message::Home(Msg::Download)))]);
    container(col).padding(20).style(theme::card).into()
}

fn playlist_card<'a>(app: &'a App, info: &'a MediaInfo) -> El<'a> {
    let h = &app.home;
    let n = info.entries.len();
    let head = row![
        thumb_view(app, &info.thumbnail, 128.0, 72.0, I::ListPlus),
        column![
            text(info.title.clone()).size(16).font(crate::widgets::semibold()),
            small(format!("{} · {}", t("home.playlist"), tn("home.playlist_count", info.playlist_count.map(|c| c as usize).unwrap_or(n))))
        ]
        .spacing(6)
        .width(Length::Fill),
    ]
    .spacing(16);
    if n == 0 {
        return container(column![head, small(t("home.playlist_empty"))].spacing(12)).padding(20).style(theme::card).into();
    }
    let mut list = column![].spacing(2);
    for e in &info.entries {
        let on = h.selected.contains(&e.url);
        let u = e.url.clone();
        list = list.push(
            row![
                checkbox("", on).on_toggle(move |_| Message::Home(Msg::ToggleEntry(u.clone()))).size(16),
                text(e.title.clone()).size(13).width(Length::Fill),
                small(format_duration(e.duration)),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .padding([4, 4]),
        );
    }
    let k = h.selected.len();
    let action: El = match h.adding {
        Some((d, tot)) => small(tf("home.adding", &[("done", &d.to_string()), ("total", &tot.to_string())])).into(),
        None => btn_icon(I::Download, tn("home.download_selection", k).to_string(), Btn::Primary, (k > 0).then_some(Message::Home(Msg::DownloadPlaylist))).into(),
    };
    container(
        column![
            head,
            kind_and_quality(app, info),
            row![
                button(small(t("home.select_all"))).style(theme::btn(Btn::Ghost)).on_press(Message::Home(Msg::SelectAll(true))),
                button(small(t("home.select_none"))).style(theme::btn(Btn::Ghost)).on_press(Message::Home(Msg::SelectAll(false))),
            ]
            .spacing(4),
            container(scrollable(list).style(theme::scroll)).max_height(320),
            row![hspace(), action].align_y(Alignment::Center),
        ]
        .spacing(12),
    )
    .padding(20)
    .style(theme::card)
    .into()
}
