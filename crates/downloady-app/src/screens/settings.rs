//! Paramètres en six onglets ; chaque changement est enregistré tout de suite.

use crate::app::{on_rt, App, Message, REPO_URL, VERSION};
use crate::i18n::{t, tf};
use crate::icons::I;
use crate::theme::{self, Btn, ToastKind};
use crate::widgets::{btn, btn_icon, h1, hspace, segments, setting_row, small, El};
use downloady_core::settings::{BROWSERS, SPEED_LIMIT_MAX_KBPS};
use downloady_core::{AudioFormat, BinaryStatus, MediaProfile, SettingsData, Theme as ThemeSetting, UpdateStatus, VideoContainer, YtdlpChannel};
use iced::widget::{column, container, pick_list, row, text, text_input, toggler};
use iced::{Alignment, Length, Task};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    General,
    Download,
    Format,
    Network,
    Advanced,
    About,
}

const TABS: [Tab; 6] = [Tab::General, Tab::Download, Tab::Format, Tab::Network, Tab::Advanced, Tab::About];

#[derive(Debug, Clone)]
pub enum Msg {
    Tab(Tab),
    Arrow(bool),
    Set(Value),
    Proxy(String),
    ProxySubmit,
    Speed(String),
    SpeedSubmit,
    SpeedUnit(bool),
    Template(String),
    TemplateSubmit,
    PickDir,
    DirPicked(Option<std::path::PathBuf>),
    Reset,
    ResetConfirm(bool),
    Bins(Vec<BinaryStatus>),
    UpdateYtdlp,
    YtdlpUpdated(Result<Option<String>, String>),
    Escape,
}

pub struct State {
    pub tab: Tab,
    pub proxy: String,
    pub proxy_error: Option<String>,
    pub speed: String,
    pub speed_mb: bool,
    pub speed_error: Option<String>,
    pub template: String,
    pub template_error: Option<String>,
    pub reset_confirm: bool,
    pub bins: Vec<BinaryStatus>,
    pub ytdlp_updating: bool,
}

impl State {
    pub fn new(s: &SettingsData) -> Self {
        let mut st = Self {
            tab: Tab::General,
            proxy: String::new(),
            proxy_error: None,
            speed: String::new(),
            speed_mb: false,
            speed_error: None,
            template: String::new(),
            template_error: None,
            reset_confirm: false,
            bins: vec![],
            ytdlp_updating: false,
        };
        st.load(s);
        st
    }

    fn load(&mut self, s: &SettingsData) {
        self.proxy = s.proxy.clone();
        self.template = s.filename_template.clone();
        let k = s.speed_limit_kbps;
        if k == 0 {
            self.speed.clear();
        } else if k % 1024 == 0 {
            self.speed_mb = true;
            self.speed = (k / 1024).to_string();
        } else {
            self.speed_mb = false;
            self.speed = k.to_string();
        }
        self.proxy_error = None;
        self.speed_error = None;
        self.template_error = None;
    }
}

pub fn on_open(app: &mut App) -> Task<Message> {
    let e = app.engine.clone();
    Task::perform(on_rt(&app.rt, async move { e.binaries_status().await }), |b| Message::Settings(Msg::Bins(b)))
}

pub fn tick(_app: &mut App) -> Task<Message> {
    Task::none()
}

fn valid_proxy(p: &str) -> bool {
    let p = p.trim();
    p.is_empty() || (["http://", "https://", "socks4://", "socks5://", "socks5h://"].iter().any(|s| p.starts_with(s)) && p.len() > 10 && !p.contains(char::is_whitespace))
}

/// Applique un changement ; signale une valeur refusée par le moteur.
fn apply(app: &mut App, patch: Value) -> Task<Message> {
    let before = app.settings.clone();
    let after = app.engine.set_settings(&patch);
    let now = serde_json::to_value(&after).unwrap_or(Value::Null);
    let refused = patch.as_object().map_or(false, |o| o.iter().any(|(k, v)| now.get(k) != Some(v) && !(v.is_null() && now.get(k).is_none())));
    if refused {
        app.toast(ToastKind::Error, t("settings.refused"));
    }
    app.settings = after.clone();
    if before.language != after.language {
        crate::i18n::set_english(after.language == "en");
    }
    if before.theme != after.theme {
        app.apply_theme();
    }
    if before.minimize_to_tray != after.minimize_to_tray || before.language != after.language {
        if before.language != after.language {
            app.sync_tray_reset();
        }
        app.sync_tray();
    }
    Task::none()
}

pub fn update(app: &mut App, m: Msg) -> Task<Message> {
    match m {
        Msg::Tab(tab) => app.settings_ui.tab = tab,
        Msg::Arrow(right) => {
            if app.screen != crate::app::Screen::Settings {
                return Task::none();
            }
            let i = TABS.iter().position(|x| *x == app.settings_ui.tab).unwrap_or(0);
            let n = if right { (i + 1) % TABS.len() } else { (i + TABS.len() - 1) % TABS.len() };
            app.settings_ui.tab = TABS[n];
        }
        Msg::Set(p) => return apply(app, p),
        Msg::Proxy(s) => {
            app.settings_ui.proxy = s;
            app.settings_ui.proxy_error = None;
        }
        Msg::ProxySubmit => {
            let p = app.settings_ui.proxy.trim().to_string();
            if !valid_proxy(&p) {
                app.settings_ui.proxy_error = Some(t("settings.proxyInvalid"));
                return Task::none();
            }
            if p != app.settings.proxy {
                return apply(app, json!({ "proxy": p }));
            }
        }
        Msg::Speed(s) => {
            app.settings_ui.speed = s;
            app.settings_ui.speed_error = None;
        }
        Msg::SpeedUnit(mb) => {
            app.settings_ui.speed_mb = mb;
            return update(app, Msg::SpeedSubmit);
        }
        Msg::SpeedSubmit => {
            let s = app.settings_ui.speed.trim().replace(',', ".");
            let kbps = if s.is_empty() {
                0
            } else {
                match s.parse::<f64>() {
                    Ok(v) if v >= 0.0 && v.is_finite() => {
                        let k = if app.settings_ui.speed_mb { v * 1024.0 } else { v };
                        if k > SPEED_LIMIT_MAX_KBPS as f64 {
                            app.settings_ui.speed_error = Some(tf("settings.speedTooHigh", &[("max", &(SPEED_LIMIT_MAX_KBPS / 1024).to_string())]));
                            return Task::none();
                        }
                        k.round() as u32
                    }
                    _ => {
                        app.settings_ui.speed_error = Some(t("settings.speedInvalid"));
                        return Task::none();
                    }
                }
            };
            if kbps != app.settings.speed_limit_kbps {
                return apply(app, json!({ "speedLimitKbps": kbps }));
            }
        }
        Msg::Template(s) => {
            app.settings_ui.template = s;
            app.settings_ui.template_error = None;
        }
        Msg::TemplateSubmit => {
            let tpl = app.settings_ui.template.trim().to_string();
            if !tpl.contains("%(ext)s") {
                app.settings_ui.template_error = Some(t("settings.templateNeedExt"));
                return Task::none();
            }
            if downloady_core::settings::is_absolute(&tpl) || downloady_core::settings::contient_remontee(&tpl) {
                app.settings_ui.template_error = Some(t("settings.templateNoPath"));
                return Task::none();
            }
            if tpl != app.settings.filename_template {
                return apply(app, json!({ "filenameTemplate": tpl }));
            }
        }
        Msg::PickDir => {
            let start = app.engine.download_dir();
            return Task::perform(
                async move { rfd::AsyncFileDialog::new().set_directory(start).pick_folder().await.map(|f| f.path().to_path_buf()) },
                |p| Message::Settings(Msg::DirPicked(p)),
            );
        }
        Msg::DirPicked(p) => {
            if let Some(p) = p {
                return apply(app, json!({ "downloadDir": p.to_string_lossy() }));
            }
        }
        Msg::Reset => app.settings_ui.reset_confirm = true,
        Msg::ResetConfirm(yes) => {
            app.settings_ui.reset_confirm = false;
            if yes {
                let defaults = downloady_core::settings::to_patch(&SettingsData::default());
                let t2 = apply(app, defaults);
                let s = app.settings.clone();
                app.settings_ui.load(&s);
                app.toast(ToastKind::Success, t("settings.resetDone"));
                return t2;
            }
        }
        Msg::Bins(b) => app.settings_ui.bins = b,
        Msg::UpdateYtdlp => {
            app.settings_ui.ytdlp_updating = true;
            let e = app.engine.clone();
            return Task::perform(on_rt(&app.rt, async move { e.update_ytdlp().await }), |r| Message::Settings(Msg::YtdlpUpdated(r)));
        }
        Msg::YtdlpUpdated(r) => {
            app.settings_ui.ytdlp_updating = false;
            match r {
                Ok(_) => app.toast(ToastKind::Success, t("settings.ytdlpUpdated")),
                Err(e) => app.toast_full(ToastKind::Error, tf("settings.ytdlpUpdateFailed", &[("message", &e)]), true),
            }
            return on_open(app);
        }
        Msg::Escape => app.settings_ui.reset_confirm = false,
    }
    Task::none()
}

fn set(v: Value) -> Message {
    Message::Settings(Msg::Set(v))
}

fn toggle<'a>(on: bool, key: &'static str) -> El<'a> {
    toggler(on).on_toggle(move |b| set(json!({ key: b }))).size(20).into()
}

fn err<'a>(e: &Option<String>) -> Option<El<'a>> {
    e.as_ref().map(|e| text(e.clone()).size(12).style(theme::danger).into())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice(String, String);
impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}

fn numbers<'a>(range: std::ops::RangeInclusive<u32>, cur: u32, key: &'static str, suffix: &str) -> El<'a> {
    let opts: Vec<Choice> = range.map(|n| Choice(n.to_string(), format!("{n}{suffix}"))).collect();
    let sel = opts.iter().find(|c| c.0 == cur.to_string()).cloned();
    pick_list(opts, sel, move |c: Choice| set(json!({ key: c.0.parse::<u32>().unwrap_or(1) }))).text_size(13).into()
}

fn general(app: &App) -> El<'_> {
    let s = &app.settings;
    column![
        setting_row(t("settings.language"), None, segments(vec![("Français".into(), "fr"), ("English".into(), "en")], if s.language == "en" { "en" } else { "fr" }, |l| set(json!({ "language": l })), true)),
        setting_row(
            t("settings.theme"),
            None,
            segments(
                vec![(t("settings.themeSystem"), ThemeSetting::System), (t("settings.themeLight"), ThemeSetting::Light), (t("settings.themeDark"), ThemeSetting::Dark)],
                s.theme,
                |th| set(json!({ "theme": match th { ThemeSetting::System => "system", ThemeSetting::Light => "light", ThemeSetting::Dark => "dark" } })),
                true
            )
        ),
        setting_row(t("settings.tray"), Some(t("settings.trayHint")), toggle(s.minimize_to_tray, "minimizeToTray")),
        setting_row(t("settings.notify"), Some(t("settings.notifyHint")), toggle(s.notify_on_complete, "notifyOnComplete")),
    ]
    .into()
}

fn download(app: &App) -> El<'_> {
    let s = &app.settings;
    let u = &app.settings_ui;
    let dir = s.download_dir.clone().unwrap_or_else(|| t("settings.dirDefault"));
    let mut dir_ctl = row![btn(t("settings.dirPick"), Btn::Outline, Some(Message::Settings(Msg::PickDir))), btn_icon(I::FolderOpen, t("settings.dirOpen"), Btn::Ghost, Some(Message::OpenDownloadDir))].spacing(4);
    if s.download_dir.is_some() {
        dir_ctl = dir_ctl.push(crate::widgets::icon_btn(I::Retry, t("settings.dirReset"), Some(set(json!({ "downloadDir": Value::Null })))));
    }
    let speed = column![
        row![
            text_input(&t("settings.speedUnlimited"), &u.speed)
                .on_input(|v| Message::Settings(Msg::Speed(v)))
                .on_submit(Message::Settings(Msg::SpeedSubmit))
                .padding([6, 10])
                .size(13)
                .width(110)
                .style(theme::input(u.speed_error.is_some())),
            segments(vec![(t("settings.unitKb"), false), (t("settings.unitMb"), true)], u.speed_mb, |m| Message::Settings(Msg::SpeedUnit(m)), true),
            crate::widgets::icon_btn(I::Check, String::new(), Some(Message::Settings(Msg::SpeedSubmit))),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .push_maybe(err(&u.speed_error))
    .spacing(4);
    let template = column![
        row![
            text_input("%(title)s.%(ext)s", &u.template)
                .on_input(|v| Message::Settings(Msg::Template(v)))
                .on_submit(Message::Settings(Msg::TemplateSubmit))
                .padding([6, 10])
                .size(13)
                .width(260)
                .style(theme::input(u.template_error.is_some())),
            crate::widgets::icon_btn(I::Retry, t("settings.templateReset"), Some(set(json!({ "filenameTemplate": SettingsData::default().filename_template })))),
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    ]
    .push_maybe(err(&u.template_error))
    .spacing(4);
    column![
        setting_row(t("settings.dir"), Some(dir), dir_ctl),
        setting_row(t("settings.concurrency"), None, numbers(1..=10, s.concurrency, "concurrency", "")),
        setting_row(t("settings.fragments"), Some(t("settings.fragmentsHint")), numbers(1..=16, s.concurrent_fragments, "concurrentFragments", "")),
        setting_row(t("settings.speedLimit"), Some(t("settings.speedLimitHint")), speed),
        setting_row(t("settings.template"), Some(t("settings.templateHint")), template),
    ]
    .into()
}

fn format(app: &App) -> El<'_> {
    let s = &app.settings;
    let max = s.media_profile == MediaProfile::Max;
    let forced = max.then(|| t("settings.forcedByMax"));
    column![
        setting_row(
            t("settings.profile"),
            Some(if max { t("settings.profileMaxHint") } else { t("settings.profileCompatibleHint") }),
            segments(vec![(t("settings.profileCompatible"), MediaProfile::Compatible), (t("settings.profileMax"), MediaProfile::Max)], s.media_profile, |p| set(json!({ "mediaProfile": if p == MediaProfile::Max { "max" } else { "compatible" } })), true)
        ),
        setting_row(
            t("settings.audioFormat"),
            forced.clone(),
            segments(vec![("MP3".into(), AudioFormat::Mp3), ("M4A".into(), AudioFormat::M4a)], s.audio_format, |a| set(json!({ "audioFormat": a.as_str() })), !max)
        ),
        setting_row(
            t("settings.container"),
            forced,
            segments(vec![("MP4".into(), VideoContainer::Mp4), ("MKV".into(), VideoContainer::Mkv)], s.video_container, |c| set(json!({ "videoContainer": c.as_str() })), !max)
        ),
        setting_row(t("settings.metadata"), Some(t("settings.metadataHint")), toggle(s.embed_metadata, "embedMetadata")),
        setting_row(t("settings.thumbnail"), Some(t("settings.thumbnailHint")), toggle(s.embed_thumbnail, "embedThumbnail")),
        setting_row(t("settings.sponsorBlock"), None, toggle(s.sponsor_block_remove, "sponsorBlockRemove")),
    ]
    .into()
}

fn network(app: &App) -> El<'_> {
    let s = &app.settings;
    let u = &app.settings_ui;
    let browsers: Vec<Choice> = BROWSERS.iter().map(|b| Choice(b.to_string(), if b.is_empty() { t("settings.cookiesNone") } else { b.to_string() })).collect();
    let cur = browsers.iter().find(|c| c.0 == s.cookies_from_browser).cloned();
    let proxy = column![text_input("socks5://127.0.0.1:1080", &u.proxy)
        .on_input(|v| Message::Settings(Msg::Proxy(v)))
        .on_submit(Message::Settings(Msg::ProxySubmit))
        .padding([6, 10])
        .size(13)
        .width(260)
        .style(theme::input(u.proxy_error.is_some()))]
    .push_maybe(err(&u.proxy_error))
    .spacing(4);
    let mut col = column![
        setting_row(t("settings.proxy"), Some(t("settings.proxyHint")), proxy),
        setting_row(t("settings.cookies"), Some(t("settings.cookiesHint")), pick_list(browsers, cur, |c: Choice| set(json!({ "cookiesFromBrowser": c.0 }))).text_size(13)),
        setting_row(t("settings.ytFallback"), Some(t("settings.ytFallbackHint")), toggle(s.youtube_client_fallback, "youtubeClientFallback")),
        setting_row(t("settings.retry"), None, toggle(s.auto_retry_enabled, "autoRetryEnabled")),
    ];
    if s.auto_retry_enabled {
        let intervals: Vec<Choice> = [10u32, 30, 60, 120, 300, 600].iter().map(|n| Choice(n.to_string(), format!("{n} {}", t("settings.seconds")))).collect();
        let cur = intervals.iter().find(|c| c.0 == s.auto_retry_interval_sec.to_string()).cloned().or_else(|| Some(Choice(s.auto_retry_interval_sec.to_string(), format!("{} {}", s.auto_retry_interval_sec, t("settings.seconds")))));
        col = col.push(setting_row(t("settings.retryInterval"), None, pick_list(intervals, cur, |c: Choice| set(json!({ "autoRetryIntervalSec": c.0.parse::<u32>().unwrap_or(30) }))).text_size(13)));
        col = col.push(setting_row(t("settings.retryAttempts"), None, numbers(1..=20, s.auto_retry_max_attempts, "autoRetryMaxAttempts", "")));
    }
    col.into()
}

fn advanced(app: &App) -> El<'_> {
    let s = &app.settings;
    let u = &app.settings_ui;
    let mut bins = column![].spacing(6);
    for b in &u.bins {
        let state = if b.installed {
            b.version.clone().map(|v| format!("{} · {v}", t("settings.installed"))).unwrap_or_else(|| t("settings.installed"))
        } else if b.name == downloady_core::BinaryName::Deno {
            t("settings.denoMissing")
        } else {
            t("settings.missing")
        };
        bins = bins.push(row![text(b.name.as_str()).size(13).width(100), small(state)].align_y(Alignment::Center));
    }
    let reset: El = if u.reset_confirm {
        row![small(t("settings.resetConfirm")), btn(t("settings.cancel"), Btn::Outline, Some(Message::Settings(Msg::ResetConfirm(false)))), btn(t("settings.resetYes"), Btn::Destructive, Some(Message::Settings(Msg::ResetConfirm(true))))]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
    } else {
        btn(t("settings.resetAction"), Btn::Outline, Some(Message::Settings(Msg::Reset))).into()
    };
    column![
        setting_row(
            t("settings.channel"),
            Some(t("settings.channelHint")),
            segments(vec![(t("settings.channelStable"), YtdlpChannel::Stable), (t("settings.channelNightly"), YtdlpChannel::Nightly)], s.ytdlp_channel, |c| set(json!({ "ytdlpChannel": if c == YtdlpChannel::Nightly { "nightly" } else { "stable" } })), true)
        ),
        setting_row(t("settings.autoUpdate"), Some(t("settings.autoUpdateHint")), toggle(s.auto_update_ytdlp, "autoUpdateYtdlp")),
        setting_row(
            "yt-dlp / ffmpeg".into(),
            None,
            btn_icon(I::Refresh, if u.ytdlp_updating { t("settings.ytdlpUpdating") } else { t("settings.ytdlpUpdate") }, Btn::Outline, (!u.ytdlp_updating).then_some(Message::Settings(Msg::UpdateYtdlp)))
        ),
        bins,
        setting_row(t("settings.logsOpen"), None, btn_icon(I::FolderOpen, t("settings.logsOpen"), Btn::Ghost, Some(Message::OpenLogs))),
        setting_row(t("settings.reset"), None, reset),
    ]
    .spacing(4)
    .into()
}

fn about(app: &App) -> El<'_> {
    let up = &app.update;
    let status: El = match up.status {
        UpdateStatus::Idle => btn(t("settings.updateCheck"), Btn::Outline, Some(Message::UpdateCheck)).into(),
        UpdateStatus::Checking => small(t("settings.updateChecking")).into(),
        UpdateStatus::None => row![small(t("settings.updateNone")), btn(t("settings.updateCheck"), Btn::Ghost, Some(Message::UpdateCheck))].spacing(8).align_y(Alignment::Center).into(),
        UpdateStatus::Available => row![
            small(tf("settings.updateAvailable", &[("version", up.version.as_deref().unwrap_or(""))])),
            btn(t("settings.updateDownload"), Btn::Primary, Some(Message::UpdateDownload))
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into(),
        UpdateStatus::Downloading => small(tf("settings.updateDownloading", &[("percent", &format!("{:.0}", up.progress))])).into(),
        UpdateStatus::Ready => btn(t("settings.updateInstall"), Btn::Primary, Some(Message::UpdateInstall)).into(),
        UpdateStatus::Error => row![
            text(up.message.clone().unwrap_or_else(|| t("settings.updateUnavailable"))).size(12).style(theme::danger),
            btn(t("settings.updateCheck"), Btn::Ghost, Some(Message::UpdateCheck))
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into(),
    };
    column![
        setting_row(t("settings.version"), Some(format!("Downloady {VERSION}")), status),
        setting_row(t("settings.repo"), Some(REPO_URL.into()), btn_icon(I::External, "GitHub", Btn::Ghost, Some(Message::OpenUrl(REPO_URL.into())))),
    ]
    .into()
}

pub fn view(app: &App) -> El<'_> {
    let u = &app.settings_ui;
    let tabs = segments(
        vec![
            (t("settings.tabGeneral"), Tab::General),
            (t("settings.tabDownload"), Tab::Download),
            (t("settings.tabFormat"), Tab::Format),
            (t("settings.tabNetwork"), Tab::Network),
            (t("settings.tabAdvanced"), Tab::Advanced),
            (t("settings.tabAbout"), Tab::About),
        ],
        u.tab,
        |x| Message::Settings(Msg::Tab(x)),
        true,
    );
    let body = match u.tab {
        Tab::General => general(app),
        Tab::Download => download(app),
        Tab::Format => format(app),
        Tab::Network => network(app),
        Tab::Advanced => advanced(app),
        Tab::About => about(app),
    };
    column![row![h1(t("settings.title")), hspace()], tabs, container(body).padding([4, 20]).style(theme::card).width(Length::Fill)].spacing(16).into()
}

#[cfg(test)]
mod tests {
    #[test]
    fn proxy() {
        assert!(super::valid_proxy(""));
        assert!(super::valid_proxy("socks5://127.0.0.1:1080"));
        assert!(!super::valid_proxy("ftp://x"));
        assert!(!super::valid_proxy("127.0.0.1"));
    }
}
