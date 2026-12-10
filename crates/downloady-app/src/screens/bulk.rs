//! Accueil en masse : liste de liens, analyse par lots, ajout groupé.

use crate::app::{on_rt, App, Message, Screen};
use crate::i18n::{t, tf, tn};
use crate::icons::{icon, I};
use crate::screens::home::thumb_view;
use crate::theme::{self, Btn, ToastKind};
use crate::widgets::{btn, btn_icon, hspace, icon_btn, segments, small, El};
use downloady_core::formats::{build_audio_selector, build_video_selector, expected_ext, Prefer};
use downloady_core::urls::parse_url_list;
use downloady_core::{ActionType, BulkAnalyzeResult, BulkStatus, DownloadRequest, PlaylistExpansion};
use downloady_engine::CancelToken;
use iced::widget::{checkbox, column, container, pick_list, row, text, text_editor, text_input};
use iced::{Alignment, Length, Task};

#[derive(Debug, Clone)]
pub enum Msg {
    Edit(text_editor::Action),
    Paste,
    Import,
    Imported(Result<String, String>),
    Clear,
    Analyze,
    Result(u64, usize, BulkAnalyzeResult),
    AnalyzeDone(Vec<BulkAnalyzeResult>),
    Cancel,
    Toggle(usize),
    SelectAll(bool),
    RowKind(usize, ActionType),
    AllKind(ActionType),
    Height(crate::screens::home::HeightChoice),
    Remove(usize),
    RetryRow(usize),
    RetryFailed,
    Add,
    AddDone(usize, usize),
    PlaylistUrl(String),
    Expand,
    Expanded(Result<PlaylistExpansion, String>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum RowStatus {
    Pending,
    Ok,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct Row {
    pub url: String,
    pub status: RowStatus,
    pub title: Option<String>,
    pub thumbnail: Option<String>,
    pub selected: bool,
    pub kind: ActionType,
}

pub struct State {
    pub editor: text_editor::Content,
    pub rows: Vec<Row>,
    pub analyzing: bool,
    cancel: Option<CancelToken>,
    pub height: Option<u32>,
    pub adding: bool,
    pub playlist_url: String,
    pub expanding: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            editor: text_editor::Content::new(),
            rows: vec![],
            analyzing: false,
            cancel: None,
            height: None,
            adding: false,
            playlist_url: String::new(),
            expanding: false,
        }
    }
}

fn append_text(b: &mut State, extra: &str) {
    let mut cur = b.editor.text();
    if !cur.trim().is_empty() && !cur.ends_with('\n') {
        cur.push('\n');
    }
    cur.push_str(extra.trim());
    b.editor = text_editor::Content::with_text(&cur);
}

fn analyze_urls(app: &mut App, urls: Vec<String>) -> Task<Message> {
    if urls.is_empty() {
        return Task::none();
    }
    app.bulk.analyzing = true;
    let tok = CancelToken::new();
    app.bulk.cancel = Some(tok.clone());
    let e = app.engine.clone();
    Task::perform(on_rt(&app.rt, async move { e.analyze_many(&urls, Some(&tok)).await.1 }), |v| Message::Bulk(Msg::AnalyzeDone(v)))
}

fn apply_result(app: &mut App, r: BulkAnalyzeResult) -> Task<Message> {
    let Some(row) = app.bulk.rows.iter_mut().find(|x| x.url == r.url) else { return Task::none() };
    row.status = match r.status {
        BulkStatus::Ok => RowStatus::Ok,
        BulkStatus::Error => RowStatus::Error(r.error.clone().unwrap_or_default()),
    };
    row.selected = r.status == BulkStatus::Ok;
    row.title = r.title.clone().or(row.title.take());
    row.thumbnail = r.thumbnail.clone();
    if r.status == BulkStatus::Ok && r.heights.is_empty() && r.has_audio {
        row.kind = ActionType::Audio;
    }
    app.fetch_thumb(&r.thumbnail)
}

pub fn update(app: &mut App, m: Msg) -> Task<Message> {
    match m {
        Msg::Edit(a) => app.bulk.editor.perform(a),
        Msg::Paste => match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
            Ok(s) if !s.trim().is_empty() => append_text(&mut app.bulk, &s),
            _ => app.toast(ToastKind::Info, t("bulk.clipboard_empty")),
        },
        Msg::Import => {
            return Task::perform(
                async {
                    let f = rfd::AsyncFileDialog::new().add_filter("txt, csv", &["txt", "csv"]).pick_file().await.ok_or_else(String::new)?;
                    let p = f.path().to_path_buf();
                    let len = std::fs::metadata(&p).map(|m| m.len()).map_err(|_| t("bulk.import_failed"))?;
                    if len > 2 * 1024 * 1024 {
                        return Err(t("bulk.import_too_big"));
                    }
                    let bytes = std::fs::read(&p).map_err(|_| t("bulk.import_failed"))?;
                    Ok(String::from_utf8_lossy(&bytes).into_owned())
                },
                |r| Message::Bulk(Msg::Imported(r)),
            )
        }
        Msg::Imported(r) => match r {
            Ok(s) => append_text(&mut app.bulk, &s),
            Err(e) if e.is_empty() => {}
            Err(e) => app.toast(ToastKind::Error, e),
        },
        Msg::Clear => {
            if let Some(c) = app.bulk.cancel.take() {
                c.cancel();
            }
            let pu = std::mem::take(&mut app.bulk.playlist_url);
            app.bulk = State { playlist_url: pu, ..Default::default() };
        }
        Msg::Analyze => {
            let parsed = parse_url_list(&app.bulk.editor.text());
            let fresh: Vec<String> = parsed.urls.into_iter().filter(|u| !app.bulk.rows.iter().any(|r| &r.url == u)).collect();
            for u in &fresh {
                app.bulk.rows.push(Row { url: u.clone(), status: RowStatus::Pending, title: None, thumbnail: None, selected: false, kind: ActionType::Video });
            }
            app.bulk.editor = text_editor::Content::new();
            return analyze_urls(app, fresh);
        }
        Msg::Result(_lot, _i, r) => return apply_result(app, r),
        Msg::AnalyzeDone(v) => {
            app.bulk.analyzing = false;
            app.bulk.cancel = None;
            let tasks: Vec<_> = v.into_iter().map(|r| apply_result(app, r)).collect();
            return Task::batch(tasks);
        }
        Msg::Cancel => {
            if let Some(c) = app.bulk.cancel.take() {
                c.cancel();
            }
            app.bulk.analyzing = false;
            app.bulk.rows.retain(|r| r.status != RowStatus::Pending);
        }
        Msg::Toggle(i) => {
            if let Some(r) = app.bulk.rows.get_mut(i) {
                if r.status == RowStatus::Ok {
                    r.selected = !r.selected;
                }
            }
        }
        Msg::SelectAll(on) => {
            for r in app.bulk.rows.iter_mut().filter(|r| r.status == RowStatus::Ok) {
                r.selected = on;
            }
        }
        Msg::RowKind(i, k) => {
            if let Some(r) = app.bulk.rows.get_mut(i) {
                r.kind = k;
            }
        }
        Msg::AllKind(k) => {
            for r in &mut app.bulk.rows {
                r.kind = k;
            }
        }
        Msg::Height(h) => app.bulk.height = h.0,
        Msg::Remove(i) => {
            if i < app.bulk.rows.len() {
                app.bulk.rows.remove(i);
            }
        }
        Msg::RetryRow(i) => {
            let Some(r) = app.bulk.rows.get_mut(i) else { return Task::none() };
            r.status = RowStatus::Pending;
            let u = r.url.clone();
            return analyze_urls(app, vec![u]);
        }
        Msg::RetryFailed => {
            let mut urls = vec![];
            for r in app.bulk.rows.iter_mut().filter(|r| matches!(r.status, RowStatus::Error(_))) {
                r.status = RowStatus::Pending;
                urls.push(r.url.clone());
            }
            return analyze_urls(app, urls);
        }
        Msg::Add => {
            let s = &app.settings;
            let reqs: Vec<DownloadRequest> = app
                .bulk
                .rows
                .iter()
                .filter(|r| r.selected && r.status == RowStatus::Ok)
                .map(|r| DownloadRequest {
                    url: r.url.clone(),
                    title: r.title.clone().unwrap_or_else(|| r.url.clone()),
                    thumbnail: r.thumbnail.clone(),
                    format_selector: if r.kind == ActionType::Audio { build_audio_selector(s.media_profile, Prefer::Best) } else { build_video_selector(s.media_profile, app.bulk.height) },
                    ext: expected_ext(r.kind, s.media_profile, s.audio_format, s.video_container),
                    action_type: r.kind,
                    subtitle_lang: None,
                    section: None,
                    cookie_file: None,
                    user_agent: None,
                })
                .collect();
            if reqs.is_empty() {
                return Task::none();
            }
            app.bulk.adding = true;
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
                |(a, b)| Message::Bulk(Msg::AddDone(a, b)),
            );
        }
        Msg::AddDone(ok, ko) => {
            app.bulk.adding = false;
            if ok > 0 {
                app.toast(ToastKind::Success, tn("bulk.added", ok).to_string());
                app.bulk.rows.retain(|r| !(r.selected && r.status == RowStatus::Ok));
            }
            if ko > 0 {
                app.toast(ToastKind::Error, tn("bulk.add_failed", ko).to_string());
            }
        }
        Msg::PlaylistUrl(s) => app.bulk.playlist_url = s,
        Msg::Expand => {
            let Some(url) = downloady_core::urls::normalize_url(&app.bulk.playlist_url) else {
                app.toast(ToastKind::Error, t("bulk.playlist_invalid"));
                return Task::none();
            };
            app.bulk.expanding = true;
            let e = app.engine.clone();
            return Task::perform(on_rt(&app.rt, async move { e.expand_playlist(&url, None).await.map_err(|e| e.message) }), |r| Message::Bulk(Msg::Expanded(r)));
        }
        Msg::Expanded(r) => {
            app.bulk.expanding = false;
            match r {
                Ok(p) if p.entries.is_empty() => app.toast(ToastKind::Info, t("bulk.playlist_empty")),
                Ok(p) => {
                    let lines: Vec<String> = p.entries.iter().map(|e| e.url.clone()).collect();
                    append_text(&mut app.bulk, &lines.join("\n"));
                    app.bulk.playlist_url.clear();
                    app.toast(ToastKind::Success, tn("bulk.playlist_added", lines.len()).to_string());
                }
                Err(e) => app.toast(ToastKind::Error, tf("bulk.playlist_failed", &[("message", &e)])),
            }
        }
    }
    Task::none()
}

pub fn view(app: &App) -> El<'_> {
    let b = &app.bulk;
    let txt = b.editor.text();
    let parsed = parse_url_list(&txt);
    let mut counts = vec![tn("bulk.count_valid", parsed.urls.len()).to_string()];
    if parsed.duplicates > 0 {
        counts.push(tn("bulk.count_duplicates", parsed.duplicates).to_string());
    }
    if !parsed.invalid.is_empty() {
        counts.push(tn("bulk.count_invalid", parsed.invalid.len()).to_string());
    }
    let editor = text_editor(&b.editor).placeholder(t("bulk.placeholder")).on_action(|a| Message::Bulk(Msg::Edit(a))).height(160).size(13).padding(10);
    let tools = row![
        btn_icon(I::Paste, t("bulk.paste"), Btn::Outline, Some(Message::Bulk(Msg::Paste))),
        btn_icon(I::FileUp, t("bulk.import"), Btn::Outline, Some(Message::Bulk(Msg::Import))),
        btn(t("bulk.clear"), Btn::Ghost, Some(Message::Bulk(Msg::Clear))),
        hspace(),
        small(counts.join(" · ")),
        if b.analyzing {
            btn(t("bulk.cancel"), Btn::Outline, Some(Message::Bulk(Msg::Cancel)))
        } else {
            btn_icon(I::Search, tf("bulk.analyze_count", &[("count", &parsed.urls.len().to_string())]), Btn::Primary, (!parsed.urls.is_empty()).then_some(Message::Bulk(Msg::Analyze)))
        },
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let playlist = row![
        text_input(&t("bulk.playlist_placeholder"), &b.playlist_url)
            .on_input(|s| Message::Bulk(Msg::PlaylistUrl(s)))
            .on_submit(Message::Bulk(Msg::Expand))
            .padding([7, 12])
            .size(13)
            .style(theme::input(false)),
        btn_icon(I::ListPlus, t("bulk.playlist_expand"), Btn::Outline, (!b.expanding && !b.playlist_url.trim().is_empty()).then_some(Message::Bulk(Msg::Expand))),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let mut col = column![editor, tools, playlist].spacing(12);
    if !parsed.invalid.is_empty() {
        let mut inv: Vec<String> = parsed.invalid.iter().take(3).cloned().collect();
        if parsed.invalid.len() > 3 {
            inv.push(tf("bulk.invalid_more", &[("count", &(parsed.invalid.len() - 3).to_string())]));
        }
        col = col.push(text(inv.join("\n")).size(12).style(theme::danger));
    }
    if b.rows.is_empty() {
        return col.into();
    }

    let ok = b.rows.iter().filter(|r| r.status == RowStatus::Ok).count();
    let ko = b.rows.iter().filter(|r| matches!(r.status, RowStatus::Error(_))).count();
    let pending = b.rows.len() - ok - ko;
    let mut summary = vec![tn("bulk.summary_ok", ok).to_string()];
    if ko > 0 {
        summary.push(tn("bulk.summary_error", ko).to_string());
    }
    if pending > 0 {
        summary.push(tf("bulk.progress", &[("done", &(ok + ko).to_string()), ("total", &b.rows.len().to_string())]));
    }
    let mut hopts = vec![crate::screens::home::HeightChoice(None)];
    hopts.extend([2160, 1440, 1080, 720, 480, 360].map(|h| crate::screens::home::HeightChoice(Some(h))));
    let all_kind = b.rows.first().map(|r| r.kind).unwrap_or(ActionType::Video);
    let mut bar = row![
        small(summary.join(" · ")),
        hspace(),
        small(t("bulk.all_as")),
        segments(vec![(t("bulk.video"), ActionType::Video), (t("bulk.audio"), ActionType::Audio)], all_kind, |k| Message::Bulk(Msg::AllKind(k)), true),
        pick_list(hopts, Some(crate::screens::home::HeightChoice(b.height)), |h| Message::Bulk(Msg::Height(h))).text_size(13),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if ko > 0 {
        bar = bar.push(btn(t("bulk.retry_failed"), Btn::Ghost, Some(Message::Bulk(Msg::RetryFailed))));
    }
    col = col.push(bar);
    col = col.push(row![
        crate::widgets::btn(t("bulk.select_all"), Btn::Ghost, Some(Message::Bulk(Msg::SelectAll(true)))),
        crate::widgets::btn(t("bulk.select_none"), Btn::Ghost, Some(Message::Bulk(Msg::SelectAll(false)))),
    ]);
    let mut list = column![].spacing(6);
    for (i, r) in b.rows.iter().enumerate() {
        let status: El = match &r.status {
            RowStatus::Pending => small(t("bulk.row_pending")).into(),
            RowStatus::Ok => segments(vec![(t("bulk.video"), ActionType::Video), (t("bulk.audio"), ActionType::Audio)], r.kind, move |k| Message::Bulk(Msg::RowKind(i, k)), true),
            RowStatus::Error(_) => row![icon(I::CircleAlert).style(theme::danger), icon_btn(I::Retry, t("bulk.retry_row"), Some(Message::Bulk(Msg::RetryRow(i))))].spacing(4).align_y(Alignment::Center).into(),
        };
        let mut info = column![text(r.title.clone().unwrap_or_else(|| r.url.clone())).size(13)].spacing(2);
        info = info.push(match &r.status {
            RowStatus::Error(e) => text(if e.is_empty() { t("bulk.row_error") } else { e.clone() }).size(12).style(theme::danger),
            _ => small(downloady_core::urls::host_of(&r.url)),
        });
        list = list.push(
            container(
                row![
                    checkbox("", r.selected).on_toggle_maybe((r.status == RowStatus::Ok).then_some(move |_| Message::Bulk(Msg::Toggle(i)))).size(16),
                    thumb_view(app, &r.thumbnail, 64.0, 36.0, I::Film),
                    info.width(Length::Fill),
                    status,
                    icon_btn(I::X, t("bulk.remove_row"), Some(Message::Bulk(Msg::Remove(i)))),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding(8)
            .style(theme::card),
        );
    }
    col = col.push(list);
    let n = b.rows.iter().filter(|r| r.selected && r.status == RowStatus::Ok).count();
    col = col.push(row![
        crate::widgets::btn(t("bulk.view_downloads"), Btn::Ghost, Some(Message::Nav(Screen::Downloads))),
        hspace(),
        btn_icon(I::Download, tf("bulk.add", &[("count", &n.to_string())]), Btn::Primary, (n > 0 && !b.adding).then_some(Message::Bulk(Msg::Add))),
    ]);
    col.into()
}
