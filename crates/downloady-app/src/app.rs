//! État global, messages, cadre de la fenêtre (barre de titre, rail, toasts).

use crate::i18n::{t, tn};
use crate::icons::{icon, sized, I};
use crate::screens::{bulk, downloads, files, home, settings, setup};
use crate::theme::{self, Btn, ToastKind};
use crate::widgets::{btn, El};
use downloady_core::{DownloadItem, DownloadStatus, MediaProbe, SettingsData, Theme as ThemeSetting, UpdateState};
use downloady_engine::updater::Updater;
use downloady_engine::{Engine, EngineEvent};
use downloady_store::{WindowState, WindowStateStore};
use downloady_win::notifier::{CompletionNotifier, GROUPING_MS};
use downloady_win::taskbar::TaskbarAggregator;
use downloady_win::tray::{Tray, TrayEvent};
use iced::widget::{button, column, container, image, mouse_area, opaque, row, scrollable, stack, text, Space};
use iced::{event, keyboard, window, Alignment, Element, Event, Length, Padding, Point, Size, Subscription, Task, Theme};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const REPO_URL: &str = "https://github.com/Clemboubou/Downloady-rs";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Screen {
    Home,
    Files,
    Downloads,
    Settings,
}

#[derive(Debug, Clone)]
pub enum Thumb {
    Loading,
    Ready(image::Handle),
    Failed,
}

#[derive(Debug, Clone)]
pub enum ProbeState {
    Loading,
    Done(Option<MediaProbe>),
}

pub struct ToastMsg {
    pub id: u64,
    pub kind: ToastKind,
    pub text: String,
    pub until: Option<Instant>,
    pub hovered: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    Engine(EngineEvent),
    Resync,
    Tick,
    Nav(Screen),
    CycleTheme,
    // Fenêtre
    GotWindow(Option<window::Id>),
    Hwnd(isize),
    TitlePressed,
    Minimize,
    ToggleMaximize,
    CloseRequested,
    Maximized(bool),
    WinMoved(Point),
    WinResized(Size),
    QuitAnswer(bool),
    Quit,
    Exit,
    KeyNav(Screen),
    Escape,
    FileDropped(std::path::PathBuf),
    // Toasts
    ToastHover(u64, bool),
    ToastClose(u64),
    // Actions communes
    OpenPath(String),
    ShowInFolder(String),
    OpenDownloadDir,
    OpenLogs,
    OpenUrl(String),
    /// Échec d'une action Explorateur lancée hors du fil de l'interface (message prêt à afficher).
    ShellFailed(String),
    Copy(String),
    Thumb(String, Option<Vec<u8>>),
    ProbeDone(String, Option<MediaProbe>),
    UpdateState(UpdateState),
    UpdateCheck,
    UpdateDownload,
    UpdateInstall,
    BackgroundDone,
    // Écrans
    Setup(setup::Msg),
    Home(home::Msg),
    Bulk(bulk::Msg),
    Downloads(downloads::Msg),
    Files(files::Msg),
    Settings(settings::Msg),
}

pub struct Boot {
    pub engine: Arc<Engine>,
    pub rt: tokio::runtime::Handle,
    pub instance_rx: tokio::sync::mpsc::UnboundedReceiver<Vec<String>>,
    pub initial_link: Option<String>,
    pub window_store: WindowStateStore,
    pub window_state: WindowState,
    pub icon_rgba: Option<(Vec<u8>, u32, u32)>,
    pub hidden: bool,
}

pub struct App {
    pub engine: Arc<Engine>,
    pub rt: tokio::runtime::Handle,
    pub updater: Arc<Updater>,
    pub window: Option<window::Id>,
    pub hwnd: Option<isize>,
    pub maximized: bool,
    pub visible: bool,
    pub width: f32,
    pub screen: Screen,
    pub ready: bool,
    pub settings: SettingsData,
    pub items: Vec<DownloadItem>,
    pub thumbs: HashMap<String, Thumb>,
    pub probes: HashMap<String, ProbeState>,
    probe_queue: VecDeque<String>,
    probe_inflight: usize,
    pub toasts: Vec<ToastMsg>,
    toast_seq: u64,
    pub quit_confirm: Option<usize>,
    pub update: UpdateState,
    tray: Option<Tray>,
    tray_tx: std::sync::mpsc::Sender<TrayEvent>,
    tray_rx: std::sync::mpsc::Receiver<TrayEvent>,
    icon_rgba: Option<(Vec<u8>, u32, u32)>,
    instance_rx: tokio::sync::mpsc::UnboundedReceiver<Vec<String>>,
    notifier: CompletionNotifier,
    notify_due: Option<Instant>,
    taskbar: TaskbarAggregator,
    taskbar_due: Option<Instant>,
    window_store: WindowStateStore,
    pub geom: WindowState,
    geom_dirty: Option<Instant>,
    title_click: Option<Instant>,
    pub dark: bool,
    pub setup: setup::State,
    pub home: home::State,
    pub bulk: bulk::State,
    pub downloads: downloads::State,
    pub files: files::State,
    pub settings_ui: settings::State,
}

/// Exécute `f` sur le runtime du moteur et rend son résultat à iced.
/// Action Shell sur un fil à part : un Explorateur lent ne fige jamais l'interface.
fn shell_task(f: impl FnOnce() -> Result<(), String> + Send + 'static) -> Task<Message> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    Task::perform(async move { rx.await.unwrap_or(Ok(())) }, |r| match r {
        Ok(()) => Message::ShellFailed(String::new()),
        Err(e) => Message::ShellFailed(e),
    })
}

pub fn on_rt<T: Send + 'static>(rt: &tokio::runtime::Handle, f: impl Future<Output = T> + Send + 'static) -> impl Future<Output = T> {
    let h = rt.spawn(f);
    async move { h.await.expect("tâche du moteur") }
}

fn hwnd_of(h: iced::window::raw_window_handle::WindowHandle<'_>) -> isize {
    match h.as_raw() {
        iced::window::raw_window_handle::RawWindowHandle::Win32(w) => w.hwnd.get(),
        _ => 0,
    }
}

impl App {
    pub fn new(b: Boot) -> (Self, Task<Message>) {
        let settings = b.engine.settings();
        crate::i18n::set_english(settings.language == "en");
        let ready = b.engine.bin.ready();
        let items = if ready { b.engine.list() } else { vec![] };
        let mut notifier = CompletionNotifier::default();
        notifier.seed(&items);
        let (tray_tx, tray_rx) = std::sync::mpsc::channel();
        let updater = Arc::new(Updater::new(VERSION, b.engine.paths.tmp(), b.engine.logger.clone()));
        let recents = crate::recent::Recents::load(&b.engine.paths.recent());
        let mut app = App {
            rt: b.rt,
            updater,
            window: None,
            hwnd: None,
            maximized: b.window_state.maximized,
            visible: !b.hidden,
            width: b.window_state.width as f32,
            screen: Screen::Home,
            ready,
            settings: settings.clone(),
            items,
            thumbs: HashMap::new(),
            probes: HashMap::new(),
            probe_queue: VecDeque::new(),
            probe_inflight: 0,
            toasts: vec![],
            toast_seq: 0,
            quit_confirm: None,
            update: UpdateState::default(),
            tray: None,
            tray_tx,
            tray_rx,
            icon_rgba: b.icon_rgba,
            instance_rx: b.instance_rx,
            notifier,
            notify_due: None,
            taskbar: TaskbarAggregator::default(),
            taskbar_due: None,
            window_store: b.window_store,
            geom: b.window_state,
            geom_dirty: None,
            title_click: None,
            dark: true,
            setup: setup::State::default(),
            home: home::State::new(recents),
            bulk: bulk::State::default(),
            downloads: downloads::State::default(),
            files: files::State::default(),
            settings_ui: settings::State::new(&settings),
            engine: b.engine,
        };
        app.apply_theme();
        app.sync_tray();
        let mut tasks = vec![window::get_oldest().map(Message::GotWindow), app.load_thumbs()];
        if ready {
            tasks.push(app.background_start());
        }
        if let Some(link) = b.initial_link {
            tasks.push(app.deep_link(&link));
        }
        (app, Task::batch(tasks))
    }

    pub fn title(&self) -> String {
        "Downloady".into()
    }

    pub fn theme(&self) -> Theme {
        theme::iced_theme()
    }

    pub fn apply_theme(&mut self) {
        self.dark = match self.settings.theme {
            ThemeSetting::Dark => true,
            ThemeSetting::Light => false,
            ThemeSetting::System => theme::windows_prefers_dark(),
        };
        theme::set_dark(self.dark);
    }

    /// Icône de la zone de notification selon `minimizeToTray`.
    pub fn sync_tray(&mut self) {
        let want = self.settings.minimize_to_tray && self.icon_rgba.is_some();
        if want && self.tray.is_none() {
            let tx = self.tray_tx.clone();
            match Tray::start("Downloady", downloady_win::tray::labels(crate::i18n::english()), self.icon_rgba.clone(), move |e| {
                let _ = tx.send(e);
            }) {
                Ok(t) => self.tray = Some(t),
                Err(e) => self.engine.logger.warn("tray", &format!("icône indisponible : {e}")),
            }
        } else if !want && self.tray.is_some() {
            self.tray = None;
        }
    }

    /// Libellés du menu de l'icône après un changement de langue.
    pub fn sync_tray_reset(&mut self) {
        if let Some(tr) = &self.tray {
            tr.set_labels(downloady_win::tray::labels(crate::i18n::english()));
        }
    }

    /// Tâches de fond au démarrage : Deno, mise à jour de yt-dlp.
    pub fn background_start(&self) -> Task<Message> {
        let e = self.engine.clone();
        let auto = self.settings.auto_update_ytdlp;
        Task::perform(
            on_rt(&self.rt, async move {
                e.bin.ensure_deno().await;
                if auto {
                    if let Err(m) = e.update_ytdlp().await {
                        e.logger.warn("binaires", &m);
                    }
                }
            }),
            |_| Message::BackgroundDone,
        )
    }

    pub fn toast(&mut self, kind: ToastKind, text: impl Into<String>) {
        self.toast_full(kind, text, false);
    }

    /// `sticky` : erreur d'action, fermeture manuelle seulement.
    pub fn toast_full(&mut self, kind: ToastKind, text: impl Into<String>, sticky: bool) {
        self.toast_seq += 1;
        let d = match kind {
            ToastKind::Success => 4,
            ToastKind::Info => 5,
            ToastKind::Error => 9,
        };
        self.toasts.push(ToastMsg { id: self.toast_seq, kind, text: text.into(), until: (!sticky).then(|| Instant::now() + Duration::from_secs(d)), hovered: false });
        while self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    pub fn item(&self, id: &str) -> Option<&DownloadItem> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Vignettes à charger (http(s) seulement, sans referrer).
    pub fn fetch_thumb(&mut self, url: &Option<String>) -> Task<Message> {
        let Some(u) = url.clone().filter(|u| u.starts_with("http://") || u.starts_with("https://")) else { return Task::none() };
        if self.thumbs.contains_key(&u) {
            return Task::none();
        }
        self.thumbs.insert(u.clone(), Thumb::Loading);
        let u2 = u.clone();
        Task::perform(
            on_rt(&self.rt, async move {
                let c = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().ok()?;
                let r = c.get(&u2).send().await.ok()?;
                if !r.status().is_success() {
                    return None;
                }
                let b = r.bytes().await.ok()?;
                (b.len() < 8 * 1024 * 1024).then(|| b.to_vec())
            }),
            move |b| Message::Thumb(u.clone(), b),
        )
    }

    fn load_thumbs(&mut self) -> Task<Message> {
        let urls: Vec<Option<String>> = self.items.iter().take(100).map(|i| i.thumbnail.clone()).collect();
        Task::batch(urls.iter().map(|u| self.fetch_thumb(u)).collect::<Vec<_>>())
    }

    /// Sonde un fichier terminé (2 à la fois).
    pub fn request_probe(&mut self, id: &str) -> Task<Message> {
        if self.probes.contains_key(id) || self.probe_queue.iter().any(|q| q == id) {
            return Task::none();
        }
        self.probe_queue.push_back(id.to_string());
        self.pump_probes()
    }

    fn pump_probes(&mut self) -> Task<Message> {
        let mut tasks = vec![];
        while self.probe_inflight < 2 {
            let Some(id) = self.probe_queue.pop_front() else { break };
            self.probe_inflight += 1;
            self.probes.insert(id.clone(), ProbeState::Loading);
            let e = self.engine.clone();
            let id2 = id.clone();
            tasks.push(Task::perform(on_rt(&self.rt, async move { e.probe(&id2).await }), move |p| Message::ProbeDone(id.clone(), p)));
        }
        Task::batch(tasks)
    }

    fn active_count(&self) -> usize {
        self.items.iter().filter(|i| matches!(i.status, DownloadStatus::Downloading | DownloadStatus::Pending | DownloadStatus::Paused)).count()
    }

    fn running_count(&self) -> usize {
        self.items.iter().filter(|i| matches!(i.status, DownloadStatus::Downloading | DownloadStatus::Processing)).count()
    }

    fn show_window(&mut self) -> Task<Message> {
        self.visible = true;
        match self.window {
            Some(id) => Task::batch([window::change_mode(id, window::Mode::Windowed), window::minimize(id, false), window::gain_focus(id)]),
            None => Task::none(),
        }
    }

    /// Lien `downloady://` : afficher la fenêtre et analyser l'URL.
    pub fn deep_link(&mut self, raw: &str) -> Task<Message> {
        let Some(url) = downloady_win::deep_link::parse_deep_link(raw) else { return Task::none() };
        let show = self.show_window();
        if !self.ready {
            return show;
        }
        self.screen = Screen::Home;
        self.home.mode = home::Mode::Single;
        self.home.url = url;
        Task::batch([show, home::update(self, home::Msg::Analyze)])
    }

    fn apply_item(&mut self, item: DownloadItem) -> Task<Message> {
        self.taskbar.on_updated(&item);
        self.taskbar_due.get_or_insert(Instant::now() + Duration::from_millis(500));
        if self.notifier.track(&item) {
            self.notify_due = Some(Instant::now() + Duration::from_millis(GROUPING_MS));
        }
        if item.status == DownloadStatus::Completed {
            self.probes.remove(&item.id);
        }
        let thumb = self.fetch_thumb(&item.thumbnail.clone());
        match self.items.iter_mut().find(|i| i.id == item.id) {
            Some(i) => *i = item,
            None => {
                self.items.insert(0, item);
                self.items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
            }
        }
        thumb
    }

    pub fn update(&mut self, m: Message) -> Task<Message> {
        match m {
            Message::Engine(e) => match e {
                EngineEvent::Updated(i) => return self.apply_item(i),
                EngineEvent::Progress(p) => {
                    self.taskbar.on_progress(&p);
                    self.taskbar_due.get_or_insert(Instant::now() + Duration::from_millis(500));
                    if let Some(i) = self.items.iter_mut().find(|i| i.id == p.id) {
                        i.status = p.status;
                        i.progress = p.progress;
                        i.downloaded_bytes = p.downloaded_bytes;
                        i.total_bytes = p.total_bytes;
                        i.speed = p.speed;
                        i.eta = p.eta;
                    }
                }
                EngineEvent::Removed(id) => {
                    self.items.retain(|i| i.id != id);
                    self.taskbar.remove(&id);
                    self.notifier.forget(&id);
                    self.taskbar_due.get_or_insert(Instant::now() + Duration::from_millis(500));
                }
                EngineEvent::Finished(_) => {}
                EngineEvent::BinProgress(p) => return setup::update(self, setup::Msg::Progress(p)),
                EngineEvent::BulkResult(lot, i, r) => return bulk::update(self, bulk::Msg::Result(lot, i, r)),
            },
            Message::Resync => {
                self.items = self.engine.list();
            }
            Message::Tick => return self.tick(),
            Message::Nav(s) | Message::KeyNav(s) => {
                if !self.ready {
                    return Task::none();
                }
                self.screen = s;
                return match s {
                    Screen::Downloads => {
                        self.items = self.engine.list();
                        Task::none()
                    }
                    Screen::Files => files::on_open(self),
                    Screen::Settings => settings::on_open(self),
                    Screen::Home => Task::none(),
                };
            }
            Message::CycleTheme => {
                let next = match self.settings.theme {
                    ThemeSetting::System => "light",
                    ThemeSetting::Light => "dark",
                    ThemeSetting::Dark => "system",
                };
                return settings::update(self, settings::Msg::Set(serde_json::json!({ "theme": next })));
            }
            Message::GotWindow(id) => {
                self.window = id;
                if let Some(id) = id {
                    let mut t = vec![window::run_with_handle(id, hwnd_of).map(Message::Hwnd)];
                    if self.geom.maximized {
                        t.push(window::maximize(id, true));
                    }
                    return Task::batch(t);
                }
            }
            Message::Hwnd(h) => self.hwnd = (h != 0).then_some(h),
            Message::TitlePressed => {
                let now = Instant::now();
                let double = self.title_click.map_or(false, |t| now - t < Duration::from_millis(400));
                self.title_click = Some(now);
                if let Some(id) = self.window {
                    return if double { window::toggle_maximize(id) } else { window::drag(id) };
                }
            }
            Message::Minimize => {
                if let Some(id) = self.window {
                    return window::minimize(id, true);
                }
            }
            Message::ToggleMaximize => {
                if let Some(id) = self.window {
                    return window::toggle_maximize(id);
                }
            }
            Message::Maximized(m) => {
                self.maximized = m;
                self.geom.maximized = m;
                self.geom_dirty = Some(Instant::now());
            }
            Message::WinMoved(p) => {
                // Fenêtre réduite : Windows la place en (-32000, -32000), à ne pas retenir.
                if !self.maximized && p.x > -30000.0 && p.y > -30000.0 {
                    self.geom.x = Some(p.x as i32);
                    self.geom.y = Some(p.y as i32);
                    self.geom_dirty = Some(Instant::now());
                }
            }
            Message::WinResized(s) => {
                self.width = s.width;
                if let Some(id) = self.window {
                    let reduite = s.width < downloady_store::window_state::MIN_WIDTH as f32 || s.height < downloady_store::window_state::MIN_HEIGHT as f32;
                    if !self.maximized && !reduite {
                        self.geom.width = s.width as u32;
                        self.geom.height = s.height as u32;
                        self.geom_dirty = Some(Instant::now());
                    }
                    return window::get_maximized(id).map(Message::Maximized);
                }
            }
            Message::CloseRequested => {
                self.window_store.save(&self.geom);
                if self.tray.is_some() {
                    self.visible = false;
                    if let Some(id) = self.window {
                        return window::change_mode(id, window::Mode::Hidden);
                    }
                    return Task::none();
                }
                return self.update(Message::Quit);
            }
            Message::Quit => {
                let n = self.running_count();
                if n > 0 {
                    self.quit_confirm = Some(n);
                    return self.show_window();
                }
                return self.update(Message::QuitAnswer(true));
            }
            Message::QuitAnswer(yes) => {
                self.quit_confirm = None;
                if yes {
                    self.window_store.save(&self.geom);
                    if let Some(h) = self.hwnd {
                        downloady_win::taskbar::apply(h, -1.0, downloady_win::taskbar::TaskbarMode::None);
                    }
                    self.tray = None;
                    let e = self.engine.clone();
                    let tmp = self.engine.paths.tmp();
                    return Task::perform(
                        on_rt(&self.rt, async move {
                            e.shutdown().await;
                            let _ = std::fs::remove_dir_all(tmp);
                        }),
                        |_| Message::Exit,
                    );
                }
            }
            Message::Exit => return iced::exit(),
            Message::Escape => {
                if self.quit_confirm.is_some() {
                    self.quit_confirm = None;
                    return Task::none();
                }
                return match self.screen {
                    Screen::Home => home::update(self, home::Msg::Escape),
                    Screen::Files => files::update(self, files::Msg::Escape),
                    Screen::Downloads => downloads::update(self, downloads::Msg::Escape),
                    Screen::Settings => settings::update(self, settings::Msg::Escape),
                };
            }
            Message::FileDropped(p) => {
                if self.ready {
                    match self.engine.add_file(&p) {
                        Ok(_) => {
                            self.screen = Screen::Files;
                            return files::on_open(self);
                        }
                        Err(e) => self.toast(ToastKind::Error, format!("{} : {e}", t("files.err_add_file"))),
                    }
                }
            }
            Message::ToastHover(id, h) => {
                if let Some(x) = self.toasts.iter_mut().find(|x| x.id == id) {
                    x.hovered = h;
                    if !h {
                        if let Some(u) = x.until.as_mut() {
                            *u = (*u).max(Instant::now() + Duration::from_secs(2));
                        }
                    }
                }
            }
            Message::ToastClose(id) => self.toasts.retain(|x| x.id != id),
            Message::OpenPath(p) => {
                if !self.engine.knows_file_path(&p) {
                    self.toast(ToastKind::Error, t("common.open_failed"));
                } else {
                    let fail = t("common.open_failed");
                    return shell_task(move || downloady_win::shell::open_path(std::path::Path::new(&p)).map_err(|e| format!("{fail} : {e}")));
                }
            }
            Message::ShowInFolder(p) => {
                if !self.engine.knows_file_path(&p) {
                    self.toast(ToastKind::Error, t("common.show_folder_failed"));
                } else {
                    let fail = t("common.show_folder_failed");
                    return shell_task(move || downloady_win::shell::show_in_folder(std::path::Path::new(&p)).map_err(|e| format!("{fail} : {e}")));
                }
            }
            Message::OpenDownloadDir => {
                let d = self.engine.download_dir();
                return shell_task(move || {
                    downloady_win::shell::open_folder(std::path::Path::new(&d)).map_err(|e| crate::i18n::tf("downloads.open_dir_failed", &[("message", &e)]))
                });
            }
            Message::OpenLogs => {
                let d = self.engine.paths.logs();
                return shell_task(move || downloady_win::shell::open_folder(&d).map_err(|e| crate::i18n::tf("settings.logsOpenFailed", &[("message", &e)])));
            }
            Message::OpenUrl(u) => {
                return shell_task(move || downloady_win::shell::open_url(&u));
            }
            Message::ShellFailed(m) => {
                if !m.is_empty() {
                    self.toast(ToastKind::Error, m);
                }
            }
            Message::Copy(s) => match arboard::Clipboard::new().and_then(|mut c| c.set_text(s)) {
                Ok(()) => self.toast(ToastKind::Success, t("downloads.copied")),
                Err(_) => self.toast(ToastKind::Error, t("downloads.copy_failed")),
            },
            Message::Thumb(u, b) => {
                let st = match b {
                    Some(bytes) => Thumb::Ready(image::Handle::from_bytes(bytes)),
                    None => Thumb::Failed,
                };
                self.thumbs.insert(u, st);
            }
            Message::ProbeDone(id, p) => {
                self.probe_inflight = self.probe_inflight.saturating_sub(1);
                self.probes.insert(id, ProbeState::Done(p));
                return self.pump_probes();
            }
            Message::UpdateState(s) => self.update = s,
            Message::UpdateCheck => {
                self.update = UpdateState { status: downloady_core::UpdateStatus::Checking, ..Default::default() };
                let u = self.updater.clone();
                return Task::perform(on_rt(&self.rt, async move { u.check().await }), Message::UpdateState);
            }
            Message::UpdateDownload => {
                let u = self.updater.clone();
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                let fin = on_rt(&self.rt, async move {
                    let tx2 = tx.clone();
                    let s = u.download(&move |s| {
                        let _ = tx2.send(s);
                    })
                    .await;
                    let _ = tx.send(s);
                });
                self.rt.spawn(async move { fin.await });
                let flux = iced::futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|s| (Message::UpdateState(s), rx)) });
                return Task::run(flux, |m| m);
            }
            Message::UpdateInstall => match self.updater.install() {
                Ok(()) => return self.update(Message::QuitAnswer(true)),
                Err(e) => self.toast(ToastKind::Error, format!("{} : {e}", t("common.update_failed"))),
            },
            Message::BackgroundDone => {}
            Message::Setup(m) => return setup::update(self, m),
            Message::Home(m) => return home::update(self, m),
            Message::Bulk(m) => return bulk::update(self, m),
            Message::Downloads(m) => return downloads::update(self, m),
            Message::Files(m) => return files::update(self, m),
            Message::Settings(m) => return settings::update(self, m),
        }
        Task::none()
    }

    fn tick(&mut self) -> Task<Message> {
        let now = Instant::now();
        let mut tasks = vec![];
        self.toasts.retain(|x| x.hovered || x.until.map_or(true, |u| u > now));
        if self.geom_dirty.map_or(false, |d| now - d > Duration::from_millis(600)) {
            self.geom_dirty = None;
            self.window_store.save(&self.geom);
        }
        if self.taskbar_due.map_or(false, |d| now >= d) {
            self.taskbar_due = None;
            if let (Some(h), Some((f, mode))) = (self.hwnd, self.taskbar.flush()) {
                downloady_win::taskbar::apply(h, f, mode);
            }
        }
        if self.notify_due.map_or(false, |d| now >= d) {
            self.notify_due = None;
            if let Some(n) = self.notifier.flush(crate::i18n::english()) {
                let foreground = self.visible && self.hwnd.map_or(false, downloady_win::shell::is_foreground);
                if self.settings.notify_on_complete && !foreground {
                    let tx = self.tray_tx.clone();
                    if let Err(e) = downloady_win::toast::show(&n.title, &n.body, move || {
                        let _ = tx.send(TrayEvent::NoticeClicked);
                    }) {
                        self.engine.logger.warn("notification", &e);
                    }
                }
            }
        }
        while let Ok(ev) = self.tray_rx.try_recv() {
            tasks.push(match ev {
                TrayEvent::Show | TrayEvent::NoticeClicked => self.show_window(),
                TrayEvent::PauseAll => {
                    self.engine.pause_all();
                    Task::none()
                }
                TrayEvent::ResumeAll => {
                    self.engine.resume_all();
                    Task::none()
                }
                TrayEvent::OpenFolder => self.update(Message::OpenDownloadDir),
                TrayEvent::Quit => self.update(Message::Quit),
            });
        }
        while let Ok(args) = self.instance_rx.try_recv() {
            tasks.push(match downloady_win::deep_link::find_protocol_arg(&args) {
                Some(l) => self.deep_link(&l),
                None => self.show_window(),
            });
        }
        tasks.push(setup::tick(self));
        tasks.push(settings::tick(self));
        Task::batch(tasks)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let e = self.engine.clone();
        let events = Subscription::run_with_id(
            "engine-events",
            iced::futures::stream::unfold(e.subscribe(), |mut rx| async move {
                use tokio::sync::broadcast::error::RecvError;
                match rx.recv().await {
                    Ok(ev) => Some((Message::Engine(ev), rx)),
                    Err(RecvError::Lagged(_)) => Some((Message::Resync, rx)),
                    Err(RecvError::Closed) => None,
                }
            }),
        );
        Subscription::batch([
            events,
            iced::time::every(Duration::from_millis(250)).map(|_| Message::Tick),
            window::close_requests().map(|_| Message::CloseRequested),
            event::listen_with(on_event),
        ])
    }

    // ── Vue ──

    pub fn view(&self) -> Element<'_, Message> {
        let titlebar = self.titlebar();
        let body: El = if !self.ready {
            container(setup::view(self)).style(theme::content).width(Length::Fill).height(Length::Fill).into()
        } else {
            let screen: El = match self.screen {
                Screen::Home => home::view(self),
                Screen::Files => files::view(self),
                Screen::Downloads => downloads::view(self),
                Screen::Settings => settings::view(self),
            };
            let content = container(
                scrollable(container(container(screen).max_width(832)).center_x(Length::Fill).padding(Padding::from([24, 32])))
                    .style(theme::scroll)
                    .height(Length::Fill),
            )
            .style(theme::content)
            .width(Length::Fill)
            .height(Length::Fill);
            row![self.rail(), content].into()
        };
        let base = container(column![titlebar, body]).style(theme::chrome).width(Length::Fill).height(Length::Fill);
        let mut layers: Vec<El> = vec![base.into()];
        if let Some(m) = files::modal(self) {
            layers.push(m);
        }
        if let Some(n) = self.quit_confirm {
            layers.push(self.quit_dialog(n));
        }
        if !self.toasts.is_empty() {
            layers.push(self.toasts_view());
        }
        stack(layers).into()
    }

    fn titlebar(&self) -> El<'_> {
        let drag = mouse_area(
            container(row![sized(I::Download, 14u16).style(theme::primary_text), text("Downloady").size(13)].spacing(8).align_y(Alignment::Center))
                .padding(Padding::from([0, 12]))
                .center_y(32)
                .width(Length::Fill),
        )
        .on_press(Message::TitlePressed);
        let mut r = row![drag].align_y(Alignment::Center).height(32);
        if self.update.status == downloady_core::UpdateStatus::Ready {
            let v = self.update.version.clone().unwrap_or_default();
            r = r.push(
                button(text(crate::i18n::tf("common.update_ready_version", &[("version", &v)])).size(12))
                    .style(theme::btn(Btn::Primary))
                    .padding([3, 10])
                    .on_press(Message::UpdateInstall),
            );
            r = r.push(Space::with_width(8));
        }
        let wbtn = |i: I, tip: String, m: Message, kind: Btn| {
            crate::widgets::tip_on(button(container(sized(i, 14u16)).center(Length::Fill)).width(46).height(32).padding(0).style(theme::btn(kind)).on_press(m), tip)
        };
        r = r.push(wbtn(I::Minus, t("common.win_minimize"), Message::Minimize, Btn::Title));
        r = r.push(if self.maximized {
            wbtn(I::Restore, t("common.win_restore"), Message::ToggleMaximize, Btn::Title)
        } else {
            wbtn(I::Square, t("common.win_maximize"), Message::ToggleMaximize, Btn::Title)
        });
        r = r.push(wbtn(I::X, t("common.win_close"), Message::CloseRequested, Btn::TitleClose));
        r.into()
    }

    fn rail(&self) -> El<'_> {
        let narrow = self.width < 900.0;
        let n = self.active_count();
        let entry = |s: Screen, i: I, key: &str| -> El {
            let active = self.screen == s;
            let label = t(key);
            let mut inner = row![].spacing(10).align_y(Alignment::Center);
            inner = inner.push(icon(i));
            if !narrow {
                inner = inner.push(text(label.clone()).size(14).width(Length::Fill));
            }
            if s == Screen::Downloads && n > 0 {
                let b = if n > 99 { "99+".to_string() } else { n.to_string() };
                inner = inner.push(container(text(b).size(11)).padding([1, 6]).style(theme::badge));
            }
            let b = button(inner.height(Length::Fill)).height(36).width(Length::Fill).padding([0, 12]).style(theme::btn(Btn::Nav { active })).on_press(Message::Nav(s));
            let mark: El = if active { container(Space::new(3, 20)).style(theme::marker).into() } else { Space::new(3, 20).into() };
            let line = row![mark, b].spacing(4).align_y(Alignment::Center);
            if narrow {
                crate::widgets::tip_on(line, label)
            } else {
                line.into()
            }
        };
        let theme_icon = match self.settings.theme {
            ThemeSetting::System => (I::Monitor, "common.theme_system"),
            ThemeSetting::Light => (I::Sun, "common.theme_light"),
            ThemeSetting::Dark => (I::Moon, "common.theme_dark"),
        };
        let bottom = row![
            if narrow { Element::from(Space::with_width(0)) } else { crate::widgets::small(format!("v{VERSION}")).into() },
            crate::widgets::hspace(),
            crate::widgets::icon_btn(theme_icon.0, t(theme_icon.1), Some(Message::CycleTheme)),
        ]
        .align_y(Alignment::Center)
        .padding([0, 8]);
        container(
            column![
                entry(Screen::Home, I::Home, "nav.home"),
                entry(Screen::Files, I::FolderDown, "nav.files"),
                entry(Screen::Downloads, I::Download, "nav.downloads"),
                entry(Screen::Settings, I::Settings, "nav.settings"),
                Space::with_height(Length::Fill),
                bottom,
            ]
            .spacing(4)
            .padding(Padding { top: 12.0, right: 8.0, bottom: 12.0, left: 0.0 }),
        )
        .width(if narrow { 64 } else { 208 })
        .height(Length::Fill)
        .into()
    }

    fn toasts_view(&self) -> El<'_> {
        let mut col = column![].spacing(8).width(352);
        for x in &self.toasts {
            let ic = match x.kind {
                ToastKind::Success => I::CircleCheck,
                ToastKind::Info => I::Info,
                ToastKind::Error => I::CircleAlert,
            };
            let c = x.kind.color();
            let card = container(
                row![
                    container(Space::new(3, Length::Fill)).style(move |_t: &Theme| container::Style { background: Some(c.into()), ..Default::default() }),
                    icon(ic).color(c),
                    text(x.text.clone()).size(13).width(Length::Fill),
                    crate::widgets::icon_btn(I::X, String::new(), Some(Message::ToastClose(x.id))),
                ]
                .spacing(10)
                .align_y(Alignment::Center)
                .height(Length::Shrink),
            )
            .padding(Padding { top: 6.0, right: 6.0, bottom: 6.0, left: 0.0 })
            .style(theme::toast(x.kind));
            col = col.push(mouse_area(card).on_enter(Message::ToastHover(x.id, true)).on_exit(Message::ToastHover(x.id, false)));
        }
        container(col).align_right(Length::Fill).align_bottom(Length::Fill).padding(16).into()
    }

    fn quit_dialog(&self, n: usize) -> El<'_> {
        let card = container(
            column![
                text(tn("common.quit_running", n).to_string()).size(15).font(crate::widgets::semibold()),
                text(t("common.quit_detail")).size(13).style(theme::muted),
                row![
                    crate::widgets::hspace(),
                    btn(t("common.cancel"), Btn::Outline, Some(Message::QuitAnswer(false))),
                    btn(t("common.quit"), Btn::Destructive, Some(Message::QuitAnswer(true))),
                ]
                .spacing(8),
            ]
            .spacing(12),
        )
        .padding(20)
        .width(384)
        .style(theme::floating);
        modal_layer(card.into(), Message::QuitAnswer(false))
    }
}

/// Couche modale : fond semi-opaque ; clic dehors = `on_dismiss`.
pub fn modal_layer<'a>(card: El<'a>, on_dismiss: Message) -> El<'a> {
    opaque(mouse_area(container(opaque(card)).center(Length::Fill).style(theme::backdrop)).on_press(on_dismiss))
}

fn on_event(e: Event, status: event::Status, _id: window::Id) -> Option<Message> {
    match e {
        Event::Window(window::Event::Moved(p)) => Some(Message::WinMoved(p)),
        Event::Window(window::Event::Resized(s)) => Some(Message::WinResized(s)),
        Event::Window(window::Event::FileDropped(p)) => Some(Message::FileDropped(p)),
        Event::Keyboard(keyboard::Event::KeyPressed { key, physical_key, modifiers, .. }) => {
            use keyboard::key::{Code, Named, Physical};
            if key == keyboard::Key::Named(Named::Escape) {
                return Some(Message::Escape);
            }
            if modifiers.control() && !modifiers.alt() && !modifiers.logo() {
                let s = match physical_key {
                    Physical::Code(Code::Digit1 | Code::Numpad1) => Some(Screen::Home),
                    Physical::Code(Code::Digit2 | Code::Numpad2) => Some(Screen::Files),
                    Physical::Code(Code::Digit3 | Code::Numpad3) => Some(Screen::Downloads),
                    Physical::Code(Code::Digit4 | Code::Numpad4) => Some(Screen::Settings),
                    Physical::Code(Code::Comma) => Some(Screen::Settings),
                    _ => None,
                };
                return s.map(Message::KeyNav);
            }
            if status == event::Status::Ignored {
                if let keyboard::Key::Named(Named::ArrowLeft | Named::ArrowRight) = key {
                    let right = key == keyboard::Key::Named(Named::ArrowRight);
                    return Some(Message::Settings(settings::Msg::Arrow(right)));
                }
            }
            None
        }
        _ => None,
    }
}
