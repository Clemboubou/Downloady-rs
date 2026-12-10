//! Downloady : interface native (iced) au-dessus du moteur yt-dlp / ffmpeg.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod i18n;
mod icons;
mod recent;
mod screens;
mod theme;
mod widgets;

use app::{App, Boot};
use downloady_engine::{Engine, RealRunner};
use downloady_store::window_state::{Zone, MIN_HEIGHT, MIN_WIDTH};
use downloady_store::{AppPaths, WindowStateStore};
use downloady_win::single_instance::{claim, Claim};
use std::sync::Arc;

const ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

fn decode_icon() -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory_with_format(ICON_PNG, image::ImageFormat::Png).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

fn fatal(msg: &str) -> ! {
    let _ = rfd::MessageDialog::new().set_title("Downloady").set_description(msg).set_level(rfd::MessageLevel::Error).show();
    std::process::exit(1);
}

fn main() {
    downloady_engine::updater::purge_old_exes();
    let args: Vec<String> = std::env::args().collect();

    // Moteur sur son propre runtime (iced garde le sien pour l'interface).
    let rt: &'static tokio::runtime::Runtime = Box::leak(Box::new(
        tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().thread_name("downloady-engine").build().unwrap_or_else(|e| fatal(&e.to_string())),
    ));
    let instance_rx = match rt.block_on(claim(&args)) {
        Claim::Primary(rx) => rx,
        Claim::Forwarded => return,
    };

    let paths = AppPaths::detect();
    let _ = std::fs::create_dir_all(&paths.user_data);
    // Dossier de test (DOWNLOADY_USER_DATA) : ne pas toucher au protocole de l'installation réelle.
    if std::env::var_os("DOWNLOADY_USER_DATA").is_none() {
        if let Ok(exe) = std::env::current_exe() {
            let _ = downloady_win::deep_link::register_protocol(&exe);
        }
    }
    let icon_file = paths.user_data.join("icon.png");
    if !icon_file.exists() {
        let _ = std::fs::write(&icon_file, ICON_PNG);
    }
    let _ = downloady_win::toast::register("Downloady", Some(&icon_file));

    let engine = {
        let _g = rt.enter();
        Engine::start(paths.clone(), Arc::new(RealRunner)).unwrap_or_else(|e| fatal(&format!("Démarrage impossible : {e}")))
    };

    let zones: Vec<Zone> = downloady_win::shell::monitor_work_areas().into_iter().map(|(x, y, width, height)| Zone { x, y, width, height }).collect();
    let window_store = WindowStateStore::new(paths.window_state());
    let ws = window_store.load(&zones);
    let icon_rgba = decode_icon();
    let initial_link = downloady_win::deep_link::find_protocol_arg(&args[1..]);
    let hidden = args.iter().any(|a| a == "--hidden");

    let window_icon = icon_rgba.as_ref().and_then(|(px, w, h)| iced::window::icon::from_rgba(px.clone(), *w, *h).ok());
    let position = match (ws.x, ws.y) {
        (Some(x), Some(y)) => iced::window::Position::Specific(iced::Point::new(x as f32, y as f32)),
        _ => iced::window::Position::Centered,
    };
    let settings = iced::window::Settings {
        size: iced::Size::new(ws.width as f32, ws.height as f32),
        position,
        min_size: Some(iced::Size::new(MIN_WIDTH as f32, MIN_HEIGHT as f32)),
        decorations: false,
        icon: window_icon,
        exit_on_close_request: false,
        visible: !hidden,
        ..Default::default()
    };

    let boot = Boot { engine, rt: rt.handle().clone(), instance_rx, initial_link, window_store, window_state: ws, icon_rgba, hidden };
    let mut boot = Some(boot);
    let r = iced::application(App::title, App::update, App::view)
        .subscription(App::subscription)
        .theme(App::theme)
        .window(settings)
        .font(icons::FONT_BYTES)
        .default_font(iced::Font::with_name("Segoe UI"))
        .antialiasing(true)
        .run_with(move || App::new(boot.take().expect("démarrage unique")));
    if let Err(e) = r {
        fatal(&format!("Interface indisponible : {e}"));
    }
}
