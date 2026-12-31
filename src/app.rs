#![allow(clippy::collapsible_if)]

mod log_view;
use log_view::LogView;
use std::collections::HashMap;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{Datelike, Local, NaiveDate};
use eframe::egui::{self, Color32, RichText, Stroke, TextureHandle, ViewportBuilder};
use serde_json::json;

use crate::admin;
use crate::agenda::Event;
use crate::camera::{self, Camera, Manager as CameraManager};
use crate::config;
use crate::crypto;
use crate::logger::{LogEvent, LogLevel, Logger};
use crate::maintenance::{self, TOP_APPS, Task};
use crate::nest;
use crate::network;
use crate::remote::access::{self, Computer, Role};
use crate::remote::{RemoteCredentials, RemoteServer};
use crate::remote_auth;
use crate::scripts;
use crate::updater;
use crate::ziggo;
use crate::{APP_NAME, VERSION};

const MAX_LOG_LINES: usize = 5000;
type UpdateInfo = (String, Option<String>);
#[derive(Clone, Copy)]
struct Palette {
    app_bg: Color32,
    sidebar: Color32,
    surface: Color32,
    surface_alt: Color32,
    border: Color32,
    text: Color32,
    muted: Color32,
    sidebar_text: Color32,
    accent: Color32,
    accent_hover: Color32,
    accent_soft: Color32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    All,
    Apps,
    Windows,
    Drivers,
    Cleanup,
    Network,
    Remote,
    Tv,
    Cameras,
    Scripts,
    Agenda,
}

impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::All => "Update alles",
            Self::Apps => "Apps (bijwerken & installeren)",
            Self::Windows => "Alleen Windows",
            Self::Drivers => "Drivers & firmware",
            Self::Cleanup => "Cleanup (opschonen)",
            Self::Network => "Netwerk (IP-tools)",
            Self::Remote => "Remote desktop",
            Self::Tv => "Ziggo TV",
            Self::Cameras => "Camera's (Eufy & Google Nest)",
            Self::Scripts => "Scripts-bibliotheek",
            Self::Agenda => "Office Agenda",
        }
    }
}

fn remote_credentials_from_config() -> Option<RemoteCredentials> {
    let auth = config::get("remote_auth")?;
    let username = auth.get("username")?.as_str()?.to_owned();
    let password_hash = auth.get("password_hash")?.as_str()?.to_owned();
    let stored_secret = auth.get("totp_secret")?.as_str()?;
    let totp_secret = crypto::decrypt(stored_secret);
    (!username.trim().is_empty() && !password_hash.is_empty() && !totp_secret.is_empty()).then_some(
        RemoteCredentials {
            username,
            password_hash,
            totp_secret,
        },
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskStatus {
    Pending,
    Running,
    Success,
    Failed,
}

impl TaskStatus {
    fn text(self) -> &'static str {
        match self {
            Self::Pending => "Wachten",
            Self::Running => "Bezig...",
            Self::Success => "Geslaagd",
            Self::Failed => "Mislukt",
        }
    }

    fn color(self) -> Color32 {
        match self {
            Self::Pending => Color32::from_rgb(156, 163, 175),
            Self::Running => Color32::from_rgb(217, 119, 6),
            Self::Success => Color32::from_rgb(22, 163, 74),
            Self::Failed => Color32::from_rgb(220, 38, 38),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Theme {
    Standard,
    Dark,
    HighContrast,
}

impl Theme {
    fn config(self) -> &'static str {
        match self {
            Self::Standard => "standaard",
            Self::Dark => "donker",
            Self::HighContrast => "hoog_contrast",
        }
    }

    fn from_config(value: &str) -> Self {
        match value {
            "donker" => Self::Dark,
            "hoog_contrast" => Self::HighContrast,
            _ => Self::Standard,
        }
    }
}

#[derive(Default)]
struct Dialogs {
    settings: bool,
    cameras: bool,
    nest_instructions: bool,
    onvif_instructions: bool,
    recordings: bool,
    about: bool,
    version: bool,
    whats_new: bool,
    remote_auth_setup: bool,
    remote_pairing: bool,
    message: Option<(String, String)>,
}

pub struct ToolkitApp {
    page: Page,
    nav_search: String,
    logger: Logger,
    log_receiver: Receiver<LogEvent>,
    logs: LogView,
    running: Arc<AtomicBool>,
    task_statuses: Arc<Mutex<[TaskStatus; 4]>>,
    auto_mode: bool,
    auto_started: bool,
    auto_done_at: Option<Instant>,
    auto_reboot: bool,
    topmost: bool,
    theme: Theme,
    dialogs: Dialogs,
    remote: RemoteServer,
    remote_password: String,
    remote_username: String,
    remote_role: Role,
    computer: Computer,
    remote_notice: String,
    remote_password_confirmation: String,
    remote_totp_code: String,
    remote_setup_secret: Option<String>,
    remote_setup_hash: Option<String>,
    remote_auth_error: Option<String>,
    remote_setup_qr: Option<TextureHandle>,
    remote_pairing_qr: Option<TextureHandle>,
    remote_account_configured: bool,
    ziggo: Option<Child>,
    cameras: CameraManager,
    camera_textures: HashMap<usize, TextureHandle>,
    camera_solo: Option<usize>,
    selected_camera: Option<usize>,
    camera_name: String,
    camera_url: String,
    camera_type: String,
    camera_ip: String,
    camera_port: String,
    camera_username: String,
    camera_password: String,
    camera_import: String,
    cam_rows: u32,
    cam_columns: u32,
    cam_raster: String,
    nest_client_id: String,
    nest_client_secret: String,
    nest_project_id: String,
    office_ics: String,
    winget_selected: usize,
    winget_search: String,
    winget_id: String,
    script_manifest: scripts::Manifest,
    refresh_manifest: bool,
    script_category: String,
    script_selected: Option<usize>,
    script_preview: Arc<Mutex<String>>,
    script_preview_busy: bool,
    agenda_events: Arc<Mutex<Vec<Event>>>,
    agenda_year: i32,
    agenda_month: u32,
    agenda_status: Arc<Mutex<String>>,
    update_available: Option<UpdateInfo>,
    update_result: Arc<Mutex<Option<UpdateInfo>>>,
    update_checking: Arc<AtomicBool>,
    schedule_daily: bool,
    recording_selected: Option<usize>,
    window_topmost: bool,
    is_admin: bool,
    reboot_pending: bool,
    next_reboot_check: Instant,
    was_running: bool,
    schedule_result: Option<Receiver<Result<String, String>>>,
}

fn compact_menu(style: &mut egui::Style) {
    egui::containers::menu::menu_style(style);
    style.spacing.interact_size.y = 24.0;
    style.spacing.item_spacing.y = 2.0;
    style.spacing.button_padding = egui::vec2(7.0, 2.0);
    style.animation_time = 0.0;
}

pub fn run() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1040.0, 740.0])
            .with_min_inner_size([880.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        &format!("{APP_NAME} v{VERSION}"),
        options,
        Box::new(|cc| Ok(Box::new(ToolkitApp::new(cc)))),
    )
}

impl ToolkitApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let (sender, receiver) = mpsc::channel();
        let logger = Logger::new(Some(sender)).expect("logbestand aanmaken");
        let now = Local::now();
        let nest = nest::config();
        let mut manifest = scripts::load_cache();
        if manifest.categorieen.is_empty() {
            manifest = Default::default();
        }
        let script_category = manifest
            .categorieen
            .keys()
            .next()
            .cloned()
            .unwrap_or_default();
        let theme = Theme::from_config(
            &config::get_string("ui_thema").unwrap_or_else(|| "standaard".into()),
        );
        let app = Self {
            page: Page::All,
            nav_search: String::new(),
            logger,
            log_receiver: receiver,
            logs: LogView::default(),
            running: Arc::new(AtomicBool::new(false)),
            task_statuses: Arc::new(Mutex::new([TaskStatus::Pending; 4])),
            auto_mode: std::env::args().any(|arg| arg == "--auto"),
            auto_started: false,
            auto_done_at: None,
            auto_reboot: false,
            topmost: config::get_bool("altijd_voorgrond", true),
            theme,
            dialogs: Dialogs::default(),
            remote: RemoteServer::new(),
            remote_password: String::new(),
            remote_role: Role::Admin,
            computer: Computer::default(),
            remote_notice: String::new(),
            remote_username: config::get("remote_auth")
                .and_then(|auth| auth.get("username")?.as_str().map(ToOwned::to_owned))
                .unwrap_or_default(),
            remote_password_confirmation: String::new(),
            remote_totp_code: String::new(),
            remote_setup_secret: None,
            remote_setup_hash: None,
            remote_auth_error: None,
            remote_setup_qr: None,
            remote_pairing_qr: None,
            remote_account_configured: remote_credentials_from_config().is_some(),
            ziggo: None,
            cameras: CameraManager::new(),
            camera_textures: HashMap::new(),
            camera_solo: None,
            selected_camera: None,
            camera_name: String::new(),
            camera_url: String::new(),
            camera_type: "rtsp".into(),
            camera_ip: String::new(),
            camera_port: "80".into(),
            camera_username: String::new(),
            camera_password: String::new(),
            camera_import: String::new(),
            cam_rows: config::get_u64("cam_raster_rijen", 2) as u32,
            cam_columns: config::get_u64("cam_raster_kolommen", 2) as u32,
            cam_raster: camera::raster_choice(),
            nest_client_id: nest.client_id,
            nest_client_secret: nest.client_secret,
            nest_project_id: nest.project_id,
            office_ics: config::get_string("office_agenda_ics").unwrap_or_default(),
            winget_selected: 0,
            winget_search: String::new(),
            winget_id: TOP_APPS[0].1.into(),
            script_manifest: manifest,
            refresh_manifest: false,
            script_category,
            script_selected: None,
            script_preview: Arc::new(Mutex::new(String::new())),
            script_preview_busy: false,
            agenda_events: Arc::new(Mutex::new(Vec::new())),
            agenda_year: now.year(),
            agenda_month: now.month(),
            agenda_status: Arc::new(Mutex::new(
                "Klik op Verversen om de agenda op te halen.".into(),
            )),
            update_available: None,
            update_result: Arc::new(Mutex::new(None)),
            update_checking: Arc::new(AtomicBool::new(false)),
            schedule_daily: true,
            recording_selected: None,
            window_topmost: false,
            is_admin: admin::is_admin(),
            reboot_pending: admin::reboot_pending(),
            next_reboot_check: Instant::now() + Duration::from_secs(30),
            was_running: false,
            schedule_result: None,
        };
        app.apply_theme(&cc.egui_ctx);
        app.check_update(true, &cc.egui_ctx);
        if !app.is_admin {
            app.logger.log(
                "Zonder admin-rechten zullen veel taken mislukken.",
                LogLevel::Warning,
            );
        }
        app
    }

    fn running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    fn start_action<F>(&mut self, action: F)
    where
        F: FnOnce(&Logger) + Send + 'static,
    {
        if self.running.swap(true, Ordering::Relaxed) {
            return;
        }
        let running = self.running.clone();
        let logger = self.logger.clone();
        thread::spawn(move || {
            action(&logger);
            running.store(false, Ordering::Relaxed);
        });
    }

    fn start_tasks(&mut self, tasks: Vec<Task>) {
        if self.running.swap(true, Ordering::Relaxed) {
            return;
        }
        let statuses = self.task_statuses.clone();
        for task in &tasks {
            statuses.lock().expect("task statuses")[task_index(*task)] = TaskStatus::Pending;
        }
        let running = self.running.clone();
        let logger = self.logger.clone();
        let auto_reboot = self.auto_reboot;
        thread::spawn(move || {
            for task in tasks {
                statuses.lock().expect("task statuses")[task_index(task)] = TaskStatus::Running;
                let ok = maintenance::run_task(task, auto_reboot, &logger);
                statuses.lock().expect("task statuses")[task_index(task)] = if ok {
                    TaskStatus::Success
                } else {
                    TaskStatus::Failed
                };
                logger.log(
                    format!(
                        "{}: {}",
                        task.label(),
                        if ok { "Geslaagd" } else { "Mislukt" }
                    ),
                    if ok {
                        LogLevel::Success
                    } else {
                        LogLevel::Error
                    },
                );
            }
            logger.log("=== Alle taken afgerond ===", LogLevel::Step);
            if admin::reboot_pending() {
                logger.log(
                    "Let op: een herstart is nodig om updates af te ronden.",
                    LogLevel::Warning,
                );
            }
            running.store(false, Ordering::Relaxed);
        });
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        let mut visuals = match self.theme {
            Theme::Dark => egui::Visuals::dark(),
            _ => egui::Visuals::light(),
        };
        let palette = self.palette();
        visuals.override_text_color = Some(palette.text);
        visuals.hyperlink_color = palette.accent;
        visuals.panel_fill = palette.app_bg;
        visuals.window_fill = palette.surface;
        visuals.extreme_bg_color = palette.surface_alt;
        visuals.window_stroke = Stroke::new(1.0_f32, palette.border);
        visuals.window_shadow = egui::Shadow {
            offset: [0, 12],
            blur: 24,
            spread: 3,
            color: Color32::from_black_alpha(if self.theme == Theme::Dark { 90 } else { 28 }),
        };
        visuals.selection.bg_fill = palette.accent_soft;
        visuals.selection.stroke = Stroke::new(1.0_f32, palette.accent);
        visuals.widgets.noninteractive.bg_fill = palette.surface;
        visuals.widgets.noninteractive.weak_bg_fill = palette.surface;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, palette.border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, palette.text);
        visuals.widgets.inactive.bg_fill = palette.surface_alt;
        visuals.widgets.inactive.weak_bg_fill = palette.surface_alt;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, palette.border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, palette.text);
        visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(8);
        visuals.widgets.hovered.bg_fill = palette.accent_soft;
        visuals.widgets.hovered.weak_bg_fill = palette.accent_soft;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, palette.accent);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, palette.text);
        visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(8);
        visuals.widgets.active.bg_fill = palette.accent;
        visuals.widgets.active.weak_bg_fill = palette.accent;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, palette.accent_hover);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
        visuals.widgets.active.corner_radius = egui::CornerRadius::same(8);
        ctx.set_visuals(visuals);
        ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(10.0, 8.0);
            style.spacing.button_padding = egui::vec2(13.0, 8.0);
            style.spacing.interact_size = egui::vec2(36.0, 36.0);
            style.spacing.window_margin = egui::Margin::same(18);
            style.spacing.menu_margin = egui::Margin::same(4);
            style.spacing.text_edit_width = 280.0;
            style.text_styles.insert(
                egui::TextStyle::Body,
                egui::FontId::new(14.0, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Button,
                egui::FontId::new(13.0, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Heading,
                egui::FontId::new(22.0, egui::FontFamily::Proportional),
            );
            style.text_styles.insert(
                egui::TextStyle::Small,
                egui::FontId::new(11.5, egui::FontFamily::Proportional),
            );
        });
    }

    fn palette(&self) -> Palette {
        match self.theme {
            Theme::Standard => Palette {
                app_bg: Color32::from_rgb(239, 243, 248),
                sidebar: Color32::from_rgb(15, 31, 52),
                surface: Color32::WHITE,
                surface_alt: Color32::from_rgb(247, 249, 252),
                border: Color32::from_rgb(218, 226, 236),
                text: Color32::from_rgb(21, 31, 48),
                muted: Color32::from_rgb(100, 116, 139),
                sidebar_text: Color32::from_rgb(222, 231, 242),
                accent: Color32::from_rgb(13, 148, 136),
                accent_hover: Color32::from_rgb(15, 118, 110),
                accent_soft: Color32::from_rgb(219, 247, 243),
            },
            Theme::Dark => Palette {
                app_bg: Color32::from_rgb(8, 16, 28),
                sidebar: Color32::from_rgb(7, 14, 25),
                surface: Color32::from_rgb(17, 29, 44),
                surface_alt: Color32::from_rgb(22, 36, 54),
                border: Color32::from_rgb(45, 64, 84),
                text: Color32::from_rgb(232, 239, 247),
                muted: Color32::from_rgb(145, 162, 182),
                sidebar_text: Color32::from_rgb(224, 234, 246),
                accent: Color32::from_rgb(45, 212, 191),
                accent_hover: Color32::from_rgb(20, 184, 166),
                accent_soft: Color32::from_rgb(19, 78, 74),
            },
            Theme::HighContrast => Palette {
                app_bg: Color32::from_rgb(240, 244, 248),
                sidebar: Color32::from_rgb(0, 0, 0),
                surface: Color32::WHITE,
                surface_alt: Color32::from_rgb(248, 250, 252),
                border: Color32::from_rgb(71, 85, 105),
                text: Color32::BLACK,
                muted: Color32::from_rgb(51, 65, 85),
                sidebar_text: Color32::WHITE,
                accent: Color32::from_rgb(29, 78, 216),
                accent_hover: Color32::from_rgb(30, 64, 175),
                accent_soft: Color32::from_rgb(219, 234, 254),
            },
        }
    }

    fn set_theme(&mut self, theme: Theme, ctx: &egui::Context) {
        self.theme = theme;
        self.apply_theme(ctx);
        if let Err(error) = config::set("ui_thema", json!(theme.config())) {
            self.show_error(error);
        }
        self.logger.log(
            format!("Thema ingesteld op: {}.", theme.config()),
            LogLevel::Success,
        );
    }

    fn check_update(&self, silent: bool, ctx: &egui::Context) {
        if self.update_checking.swap(true, Ordering::Relaxed) {
            return;
        }
        let busy = self.update_checking.clone();
        let logger = self.logger.clone();
        let repaint = ctx.clone();
        let result = self.update_result.clone();
        thread::spawn(move || {
            match updater::check(&logger) {
                Ok(Some((version, checksum))) => {
                    logger.log(
                        format!("Nieuwe versie beschikbaar: v{version} (huidig: v{VERSION})."),
                        LogLevel::Warning,
                    );
                    *result.lock().expect("update result") = Some((version, checksum));
                }
                Ok(None) if !silent => {
                    logger.log(
                        format!("Je hebt de nieuwste versie (v{VERSION})."),
                        LogLevel::Success,
                    );
                }
                Ok(None) => {}
                Err(error) => {
                    logger.log(
                        format!("Updatecontrole mislukt: {error}"),
                        LogLevel::Warning,
                    );
                }
            }
            busy.store(false, Ordering::Relaxed);
            repaint.request_repaint();
        });
    }

    fn poll_state(&mut self, ctx: &egui::Context) {
        // Bound each pass so a busy command cannot starve the menu.
        for index in 0..128 {
            let Ok(event) = self.log_receiver.try_recv() else {
                break;
            };
            self.logs.push(event);
            if index == 127 {
                ctx.request_repaint();
            }
        }
        if let Some(rx) = &self.schedule_result
            && let Ok(result) = rx.try_recv()
        {
            self.schedule_result = None;
            match result {
                Ok(message) => self.dialogs.message = Some((APP_NAME.into(), message)),
                Err(error) => self.show_error(error),
            }
        }
        if let Some(value) = self.update_result.lock().expect("update result").take() {
            self.update_available = Some(value);
        }
        if let Some(mut child) = self.ziggo.take() {
            match child.try_wait() {
                Ok(Some(_)) => self
                    .logger
                    .log("Ziggo TV-viewer is afgesloten.", LogLevel::Info),
                Ok(None) => self.ziggo = Some(child),
                Err(error) => self.logger.log(
                    format!("Ziggo-status controleren mislukt: {error}"),
                    LogLevel::Warning,
                ),
            }
        }
        if self.auto_mode && !self.auto_started {
            self.auto_started = true;
            self.start_tasks(vec![
                Task::Winget,
                Task::Windows,
                Task::Drivers,
                Task::Cleanup,
            ]);
        }
        if self.auto_mode && !self.running() && self.auto_started && self.auto_done_at.is_none() {
            self.auto_done_at = Some(Instant::now() + Duration::from_secs(15));
            self.logger.log(
                "Automatische modus: venster sluit over 15 seconden.",
                LogLevel::Info,
            );
        }
        if self
            .auto_done_at
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let running = self.running();
        if (self.was_running && !running) || Instant::now() >= self.next_reboot_check {
            self.reboot_pending = admin::reboot_pending();
            self.next_reboot_check = Instant::now() + Duration::from_secs(30);
        }
        self.was_running = running;
        let video = self.page == Page::Cameras && self.cameras.active();
        let topmost = self.topmost && video;
        if topmost != self.window_topmost {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if topmost {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
            self.window_topmost = topmost;
        }
        // Mouse and keyboard input trigger immediate frames. Timers only poll
        // background work and live sources while the UI is idle.
        let delay = if video {
            66
        } else if running || self.schedule_result.is_some() {
            80
        } else {
            300
        };
        ctx.request_repaint_after(Duration::from_millis(delay));
        if let Ok(mut status) = self.script_preview.try_lock() {
            if self.script_preview_busy && !status.is_empty() && status.as_str() != "Laden…" {
                self.script_preview_busy = false;
            }
            let _ = &mut status;
        }
    }

    fn show_error(&mut self, error: impl std::fmt::Display) {
        self.dialogs.message = Some(("Fout".into(), error.to_string()));
    }

    fn copy(&mut self, text: &str) {
        match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.set_text(text)) {
            Ok(()) => self.logger.log(
                format!("Gekopieerd naar het klembord: {text}"),
                LogLevel::Info,
            ),
            Err(error) => self
                .logger
                .log(format!("Kopiëren mislukt: {error}"), LogLevel::Error),
        }
    }

    fn set_page(&mut self, page: Page) {
        self.page = page;
        if page == Page::Scripts {
            self.refresh_manifest = true;
            self.load_script_preview();
        }
    }

    fn save_settings(&mut self) {
        self.office_ics = self.office_ics.trim().to_owned();
        if !self.office_ics.is_empty()
            && !(self.office_ics.starts_with("http://") || self.office_ics.starts_with("https://"))
        {
            self.show_error("ICS-link moet met http:// of https:// beginnen.");
            return;
        }
        let result = config::set("office_agenda_ics", json!(self.office_ics))
            .and_then(|_| config::set("altijd_voorgrond", json!(self.topmost)))
            .and_then(|_| config::remove("remote_wachtwoord"));
        match result {
            Ok(()) => self
                .logger
                .log("Instellingen opgeslagen.", LogLevel::Success),
            Err(error) => self.show_error(error),
        }
    }

    fn load_script_preview(&mut self) {
        let Some(index) = self.script_selected else {
            *self.script_preview.lock().expect("script preview") = String::new();
            return;
        };
        let Some(entry) = self
            .script_manifest
            .categorieen
            .get(&self.script_category)
            .and_then(|entries| entries.get(index))
            .cloned()
        else {
            return;
        };
        *self.script_preview.lock().expect("script preview") = "Laden…".into();
        self.script_preview_busy = true;
        let category = self.script_category.clone();
        let result = self.script_preview.clone();
        thread::spawn(move || {
            let text =
                scripts::content(&category, &entry).unwrap_or_else(|_| "(ophalen mislukt)".into());
            *result.lock().expect("script preview") = text;
        });
    }

    fn refresh_agenda(&mut self) {
        let url = self.office_ics.trim().to_owned();
        if url.is_empty() {
            *self.agenda_status.lock().expect("agenda status") =
                "Geen ICS-link ingesteld (Instellingen > Office agenda).".into();
            self.logger.log(
                "Vul eerst een Outlook ICS-link in via Instellingen.",
                LogLevel::Warning,
            );
            return;
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            *self.agenda_status.lock().expect("agenda status") =
                "ICS-link moet met http:// of https:// beginnen.".into();
            return;
        }
        *self.agenda_status.lock().expect("agenda status") = "Agenda laden…".into();
        let result = self.agenda_events.clone();
        let logger = self.logger.clone();
        let status = self.agenda_status.clone();
        thread::spawn(move || match crate::agenda::events_from_url(&url, 40) {
            Ok(events) => {
                let count = events.len();
                *result.lock().expect("agenda events") = events;
                *status.lock().expect("agenda status") =
                    format!("{count} afspraak/afspraken geladen.");
                logger.log(
                    format!("Agenda geladen: {count} afspraak/afspraken."),
                    LogLevel::Success,
                );
            }
            Err(error) => {
                *status.lock().expect("agenda status") = format!("Agenda ophalen mislukt: {error}");
                logger.log(format!("Agenda ophalen mislukt: {error}"), LogLevel::Error);
            }
        });
    }

    fn render_menu(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.spacing_mut().interact_size.y = 26.0;
        let config = egui::containers::menu::MenuConfig::default().style(compact_menu);
        egui::MenuBar::new().config(config).ui(ui, |ui| {
            ui.menu_button("Bestand", |ui| {
                if ui.button("Configuratiemap openen").clicked() {
                    let logger = self.logger.clone();
                    thread::spawn(move || {
                        if let Err(error) = open::that(config::data_dir()) {
                            logger.log(
                                format!("Configuratiemap openen mislukt: {error}"),
                                LogLevel::Error,
                            );
                        }
                    });
                    ui.close();
                }
                ui.separator();
                if ui.button("Afsluiten").clicked() {
                    if self.running() {
                        self.dialogs.message = Some((
                            APP_NAME.into(),
                            "Er lopen nog taken. Wacht tot deze klaar zijn.".into(),
                        ));
                    } else {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            });
            ui.menu_button("Bewerken", |ui| {
                if ui.button("Voorkeuren").clicked() {
                    self.dialogs.settings = true;
                }
                if ui.button("Office agenda-link instellen…").clicked() {
                    self.dialogs.settings = true;
                }
                if ui.button("Vast remote-wachtwoord instellen…").clicked() {
                    self.dialogs.settings = true;
                }
            });
            ui.menu_button("Weergave", |ui| {
                let current = self.theme;
                for (label, theme) in [
                    ("Standaard", Theme::Standard),
                    ("Hoog contrast", Theme::HighContrast),
                    ("Donker", Theme::Dark),
                ] {
                    let button = ui.add(egui::Button::new(label).selected(current == theme));
                    if button.clicked() {
                        self.set_theme(theme, ctx);
                    }
                }
            });
            ui.menu_button("Instellingen", |ui| {
                if ui.button("Volledige instellingen…").clicked() {
                    self.dialogs.settings = true;
                }
                if ui.button("Camera's beheren…").clicked() {
                    self.dialogs.cameras = true;
                }
                ui.separator();
                if ui.button("Plan automatisch (Taakplanner)").clicked() {
                    self.schedule_task();
                }
                if ui.button("Verwijder planning").clicked() {
                    self.remove_schedule();
                }
                ui.separator();
                if ui.button("Herstel Winget").clicked() {
                    self.start_action(|logger| {
                        maintenance::repair_winget(logger);
                    });
                }
                if ui.button("Herstel Windows Update").clicked() {
                    self.start_action(|logger| {
                        maintenance::repair_windows_update(logger);
                    });
                }
                ui.separator();
                if ui.button("Zoek naar update").clicked() {
                    self.check_update(false, ctx);
                }
                if ui.button("Download handmatig").clicked() {
                    self.manual_download();
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.button("Handleiding").clicked() {
                    let path = config::app_dir().join("README.md");
                    if path.exists() {
                        open::that(path).ok();
                    } else {
                        self.show_error("README.md is niet naast de executable gevonden.");
                    }
                }
                if ui.button("Over deze applicatie").clicked() {
                    self.dialogs.about = true;
                }
                if ui.button("Versie informatie").clicked() {
                    self.dialogs.version = true;
                }
                if ui.button("Nieuw in deze versie").clicked() {
                    self.dialogs.whats_new = true;
                }
            });
        });
    }

    fn render_navigation(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette();
        ui.spacing_mut().interact_size.y = 27.0;
        ui.spacing_mut().button_padding.y = 4.0;
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.style_mut().visuals.override_text_color = Some(palette.sidebar_text);
        ui.style_mut().visuals.widgets.inactive.bg_fill = Color32::from_rgba_unmultiplied(
            palette.sidebar.r(),
            palette.sidebar.g(),
            palette.sidebar.b(),
            245,
        );
        ui.style_mut().visuals.widgets.inactive.weak_bg_fill = palette.sidebar;
        ui.style_mut().visuals.widgets.inactive.bg_stroke =
            Stroke::new(1.0_f32, Color32::from_white_alpha(18));
        ui.style_mut().visuals.widgets.inactive.fg_stroke =
            Stroke::new(1.0_f32, palette.sidebar_text);
        ui.style_mut().visuals.widgets.hovered.bg_fill = Color32::from_rgb(30, 52, 80);
        ui.style_mut().visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(30, 52, 80);
        ui.style_mut().visuals.widgets.active.bg_fill = palette.accent;
        ui.style_mut().visuals.widgets.active.weak_bg_fill = palette.accent;
        ui.style_mut().visuals.selection.bg_fill = palette.accent;
        ui.add_space(4.0);
        ui.label(
            RichText::new(APP_NAME)
                .size(19.0)
                .strong()
                .color(Color32::WHITE),
        );
        ui.small(
            RichText::new(format!("SYSTEEMTOOLKIT  •  v{VERSION}"))
                .color(Color32::from_rgb(126, 148, 174)),
        );
        ui.add_space(14.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.nav_search)
                .hint_text("Zoeken…")
                .desired_width(f32::INFINITY),
        );
        ui.separator();
        let sections: [(&str, &[(Page, &str)]); 4] = [
            (
                "ONDERHOUD",
                &[
                    (Page::All, "▶  Update alles"),
                    (Page::Apps, "▼  Apps"),
                    (Page::Windows, "⊞  Alleen Windows"),
                    (Page::Drivers, "⚙  Drivers"),
                    (Page::Cleanup, "♻  Cleanup"),
                ],
            ),
            (
                "NETWERK & TOEGANG",
                &[
                    (Page::Network, "◎  Netwerk (IP-tools)"),
                    (Page::Remote, "⇄  Remote desktop"),
                ],
            ),
            (
                "MEDIA & CAMERA'S",
                &[(Page::Tv, "▣  Ziggo TV"), (Page::Cameras, "◉  Camera's")],
            ),
            (
                "EXTRA",
                &[
                    (Page::Scripts, "»  Scripts-bibliotheek"),
                    (Page::Agenda, "◷  Office Agenda"),
                ],
            ),
        ];
        let query = self.nav_search.trim().to_lowercase();
        for (section, pages) in sections {
            let visible = pages
                .iter()
                .any(|(_, label)| query.is_empty() || label.to_lowercase().contains(&query));
            if !visible {
                continue;
            }
            ui.small(
                RichText::new(section)
                    .strong()
                    .color(Color32::from_rgb(126, 148, 174)),
            );
            for (page, label) in pages {
                if !query.is_empty() && !label.to_lowercase().contains(&query) {
                    continue;
                }
                let response = ui.selectable_label(self.page == *page, *label);
                if self.page == *page {
                    ui.painter().rect_filled(
                        response.rect,
                        egui::CornerRadius::same(7),
                        Color32::from_rgba_unmultiplied(
                            palette.accent.r(),
                            palette.accent.g(),
                            palette.accent.b(),
                            205,
                        ),
                    );
                    ui.painter().text(
                        response.rect.left_center() + egui::vec2(8.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        *label,
                        egui::FontId::proportional(14.0),
                        Color32::WHITE,
                    );
                }
                if response.clicked() {
                    self.set_page(*page);
                }
            }
            ui.add_space(4.0);
        }
    }

    fn render_header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(Page::title(self.page)).size(24.0).strong());
                ui.small(
                    RichText::new("Onderhoud, beveiliging, netwerk en media vanuit één werkplek")
                        .color(self.palette().muted),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.is_admin {
                    ui.colored_label(Color32::from_rgb(22, 163, 74), "✔ Admin-rechten");
                } else {
                    ui.colored_label(Color32::from_rgb(220, 38, 38), "✖ Geen admin-rechten");
                    if ui.button("Herstart als admin").clicked() {
                        match admin::relaunch_as_admin() {
                            Ok(true) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                            Ok(false) => {
                                self.show_error("De UAC-herstart werd geweigerd of is mislukt.")
                            }
                            Err(error) => self.show_error(error),
                        }
                    }
                }
                if self.reboot_pending {
                    ui.colored_label(Color32::from_rgb(180, 83, 9), "⚠ Herstart aanbevolen");
                }
                if let Some((version, _)) = &self.update_available {
                    if ui
                        .link(format!("⬇ Download v{version}"))
                        .on_hover_text("Nieuwe versie downloaden")
                        .clicked()
                    {
                        self.download_update();
                    }
                }
            });
        });
    }

    fn render_statuses(&self, ui: &mut egui::Ui) {
        let statuses = *self.task_statuses.lock().expect("task statuses");
        if statuses.iter().all(|status| *status == TaskStatus::Pending) && !self.running() {
            return;
        }
        ui.group(|ui| {
            ui.horizontal_wrapped(|ui| {
                for (index, task) in [Task::Winget, Task::Windows, Task::Drivers, Task::Cleanup]
                    .iter()
                    .enumerate()
                {
                    let status = statuses[index];
                    ui.label(task.label());
                    ui.colored_label(status.color(), status.text());
                    ui.separator();
                }
            });
        });
    }

    fn action_button(&self, ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
        let palette = self.palette();
        ui.add_enabled(
            enabled,
            egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
                .fill(palette.accent)
                .stroke(Stroke::new(1.0_f32, palette.accent_hover))
                .corner_radius(egui::CornerRadius::same(9))
                .min_size([190.0, 38.0].into()),
        )
    }

    fn render_page(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let palette = self.palette();
        ui.add_space(6.0);
        egui::Frame::NONE
            .fill(palette.surface)
            .stroke(Stroke::new(1.0_f32, palette.border))
            .corner_radius(egui::CornerRadius::same(14))
            .inner_margin(egui::Margin::same(22))
            .outer_margin(egui::Margin::symmetric(2, 8))
            .shadow(egui::Shadow {
                offset: [0, 6],
                blur: 18,
                spread: 0,
                color: Color32::from_black_alpha(if self.theme == Theme::Dark { 55 } else { 16 }),
            })
            .show(ui, |ui| match self.page {
                Page::All => self.render_all(ui),
                Page::Apps => self.render_apps(ui),
                Page::Windows => self.render_simple_task(ui, Task::Windows, "Forceert Windows Update: zoeken, downloaden en installeren, volledig onbeheerd via de Windows Update-API.", "Windows bijwerken"),
                Page::Drivers => self.render_simple_task(ui, Task::Drivers, "Gebruikt Dell of HP-beheer; anders driverupdates via Windows Update.", "Drivers bijwerken"),
                Page::Cleanup => self.render_simple_task(ui, Task::Cleanup, "Leegt gebruikers- en systeem-temp, Windows Update-cache en de prullenbak. Toont de vrijgemaakte ruimte.", "Cleanup starten"),
                Page::Network => self.render_network(ui),
                Page::Remote => self.render_remote(ui),
                Page::Tv => self.render_tv(ui),
                Page::Cameras => self.render_cameras(ctx, ui),
                Page::Scripts => self.render_scripts(ui),
                Page::Agenda => self.render_agenda(ui),
            });
    }

    fn render_all(&mut self, ui: &mut egui::Ui) {
        ui.label("Voert achter elkaar uit: app-updates (Winget), Windows Update en driver/firmware-updates. Eén klik, geen bevestigingen.");
        if self
            .action_button(ui, "Start volledig onderhoud", !self.running())
            .clicked()
        {
            self.start_tasks(vec![Task::Winget, Task::Windows, Task::Drivers]);
        }
        self.render_statuses(ui);
    }

    fn render_simple_task(
        &mut self,
        ui: &mut egui::Ui,
        task: Task,
        description: &str,
        button: &str,
    ) {
        ui.label(description);
        if self.action_button(ui, button, !self.running()).clicked() {
            self.start_tasks(vec![task]);
        }
        ui.add_space(4.0);
        self.render_statuses(ui);
    }

    fn render_apps(&mut self, ui: &mut egui::Ui) {
        ui.label("Werk apps bij en installeer ze onbeheerd via Winget. Resultaten verschijnen in het logboek.");
        ui.separator();
        ui.heading("Bijwerken");
        if self
            .action_button(
                ui,
                "Alle apps bijwerken (winget upgrade --all)",
                !self.running(),
            )
            .clicked()
        {
            self.start_tasks(vec![Task::Winget]);
        }
        ui.heading("Top 25 populairste Winget-apps");
        egui::ScrollArea::vertical()
            .id_salt("winget-top")
            .max_height(150.0)
            .show(ui, |ui| {
                for (index, (name, id)) in TOP_APPS.iter().enumerate() {
                    if ui
                        .selectable_label(index == self.winget_selected, *name)
                        .clicked()
                    {
                        self.winget_selected = index;
                        self.winget_id = (*id).into();
                    }
                }
            });
        if self
            .action_button(ui, "Installeer geselecteerde app", !self.running())
            .clicked()
        {
            let id = TOP_APPS[self.winget_selected].1.to_owned();
            self.start_action(move |logger| {
                maintenance::winget_install(logger, &id);
            });
        }
        ui.heading("Zoeken in Winget");
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.winget_search);
            if self.action_button(ui, "Zoek", !self.running()).clicked() {
                let term = self.winget_search.clone();
                self.start_action(move |logger| {
                    maintenance::winget_search(logger, &term);
                });
            }
        });
        ui.heading("Installeren op exact ID");
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.winget_id);
            if self
                .action_button(ui, "Installeer", !self.running())
                .clicked()
            {
                let id = self.winget_id.clone();
                self.start_action(move |logger| {
                    maintenance::winget_install(logger, &id);
                });
            }
        });
        ui.small("Tip: zoek eerst op naam; kopieer daarna de waarde uit kolom Id.");
    }

    fn render_network(&mut self, ui: &mut egui::Ui) {
        ui.label(
            "Handmatige hulpmiddelen. Deze tools draaien nooit automatisch mee met onderhoud.",
        );
        ui.heading("Informatie");
        if self
            .action_button(
                ui,
                "Toon netwerkinfo (ipconfig /all + extern IP)",
                !self.running(),
            )
            .clicked()
        {
            self.start_action(|logger| {
                network::show_ip_info(logger);
            });
        }
        ui.heading("Opschonen & diagnose");
        ui.horizontal_wrapped(|ui| {
            if self
                .action_button(ui, "DNS-cache opschonen", !self.running())
                .clicked()
            {
                self.start_action(|logger| {
                    network::flush_dns(logger);
                });
            }
            if self
                .action_button(ui, "Netwerkdiagnose (ping + DNS)", !self.running())
                .clicked()
            {
                self.start_action(|logger| {
                    network::diagnose(logger);
                });
            }
        });
        ui.heading("Herstel (verstorend)");
        ui.label("Netwerk reset: DNS, IP release/renew, Winsock- en TCP/IP-reset. De verbinding valt kort weg.");
        if self
            .action_button(ui, "Netwerk resetten", !self.running())
            .clicked()
        {
            self.start_action(|logger| {
                network::reset(logger);
            });
        }
    }

    fn render_remote(&mut self, ui: &mut egui::Ui) {
        ui.label("Neem deze computer over via de browser: schermstream, muis/toetsenbord, klembord en bestandsbeheer. Inloggen vereist een wachtwoord en authenticatorcode.");
        ui.colored_label(
            Color32::from_rgb(217, 119, 6),
            "De verbinding gebruikt HTTP zonder TLS. Gebruik alleen op een vertrouwd LAN of via een VPN; stel geen routerpoort in.",
        );
        ui.heading("Status");
        if self.remote.active() {
            ui.colored_label(Color32::from_rgb(22, 163, 74), "● Actief");
            if let Some(url) = &self.remote.lan_url {
                ui.monospace(format!("LAN-adres: {url}"));
                let url = url.clone();
                if ui.button("Kopieer LAN-URL").clicked() {
                    self.copy(&url);
                }
                if ui.button("Toon QR-code voor koppelen").clicked() {
                    self.dialogs.remote_pairing = true;
                    self.remote_pairing_qr = None;
                }
            }
            if self
                .action_button(ui, "Stop webserver", !self.running())
                .clicked()
            {
                self.remote.stop(&self.logger);
            }
        } else {
            ui.colored_label(Color32::GRAY, "● Gestopt");
            if self.remote_account_configured {
                if self
                    .action_button(ui, "Start remote-webserver", !self.running())
                    .clicked()
                {
                    match remote_credentials_from_config() {
                        Some(credentials) => {
                            if let Err(error) = self.remote.start(credentials, &self.logger) {
                                self.logger.log(
                                    format!("Remote starten mislukt: {error}"),
                                    LogLevel::Error,
                                );
                            }
                        }
                        None => {
                            self.remote_account_configured = false;
                            self.show_error(
                                "De opgeslagen remote-accountinstellingen kunnen niet worden gelezen. Stel het account opnieuw in.",
                            );
                        }
                    }
                }
            } else if ui.button("Account / authenticator instellen").clicked() {
                self.open_remote_setup(Role::Admin);
            }
        }
        ui.separator();
        if self.remote.active() {
            ui.heading("Actieve sessies");
            let list = self.remote.sessions();
            if list.is_empty() {
                ui.label("Geen aangemelde apparaten.");
            }
            for session in list {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&session.username);
                    ui.small(if session.recent { "Actief" } else { "Inactief" });
                    ui.label(format!(
                        "{} | {} | sinds {}",
                        session.role.label(),
                        session.ip,
                        session.since
                    ));
                    if ui.button("Verbreken").clicked() {
                        self.remote.revoke(&session.id);
                    }
                });
            }
        }
        if self.remote_account_configured {
            ui.heading("Gebruikersrechten");
            let owner = config::get("remote_auth").unwrap_or_default();
            ui.label(format!(
                "{} (beheerder)",
                owner["username"].as_str().unwrap_or_default()
            ));
            ui.small("Gast kan meekijken. Ondersteuning mag ook Windows bedienen. Geef deze rol alleen aan vertrouwde personen.");
            if self.remote.active() {
                ui.small("Stop de webserver om accounts te wijzigen.");
            }
            ui.add_enabled_ui(!self.remote.active(), |ui| {
                let mut users = access::extra_accounts();
                let mut remove = None;
                let mut changed = false;
                for (i, row) in users.iter_mut().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(row["username"].as_str().unwrap_or_default());
                        let mut role = access::account_role(row);
                        let old = role;
                        ui.radio_value(&mut role, Role::Guest, "Gast");
                        ui.radio_value(&mut role, Role::Support, "Ondersteuning");
                        if role != old {
                            row["role"] = json!(role);
                            changed = true;
                        }
                        if ui.button("Verwijderen").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    users.remove(i);
                    changed = true;
                }
                if changed && let Err(error) = access::store_accounts(users) {
                    self.remote_notice = error.to_string();
                }
                if ui.button("Gebruiker toevoegen").clicked() {
                    self.open_remote_setup(Role::Guest);
                }
            });
        }
        ui.separator();
        ui.heading("Computeradresboek");
        for pc in access::computers() {
            ui.horizontal_wrapped(|ui| {
                ui.strong(&pc.name);
                ui.label(&pc.host);
                if ui.button("Verbinden").clicked()
                    && let Ok(url) = pc.url()
                {
                    if let Err(e) = open::that(url) {
                        self.remote_notice = e.to_string();
                    }
                }
                if ui
                    .add_enabled(!pc.mac.is_empty(), egui::Button::new("Wekken"))
                    .clicked()
                {
                    self.remote_notice = pc.wake().map_or_else(
                        |e| e.to_string(),
                        |_| "Wake-on-LAN-pakket verzonden.".into(),
                    );
                }
                if ui.button("Bewerken").clicked() {
                    self.computer = pc.clone();
                }
                if ui.button("Verwijderen").clicked() {
                    self.remote_notice = access::manage_computer("delete", pc)
                        .map_or_else(|e| e.to_string(), |_| "Computer verwijderd.".into());
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            for (hint, field) in [
                ("Naam", &mut self.computer.name),
                ("Hostnaam of IPv4", &mut self.computer.host),
                ("MAC voor Wake-on-LAN", &mut self.computer.mac),
            ] {
                ui.add(
                    egui::TextEdit::singleline(field)
                        .hint_text(hint)
                        .desired_width(165.0),
                );
            }
            if ui.button("Opslaan").clicked() {
                match access::manage_computer("save", self.computer.clone()) {
                    Ok(()) => {
                        self.computer = Computer::default();
                        self.remote_notice = "Computer opgeslagen.".into();
                    }
                    Err(e) => self.remote_notice = e.to_string(),
                }
            }
        });
        ui.small("Een bestaand adres wordt bijgewerkt. Wake-on-LAN vereist een geschikte netwerkkaart in hetzelfde netwerk.");
        ui.label(&self.remote_notice);
    }

    fn open_remote_setup(&mut self, role: Role) {
        self.remote_role = role;
        self.remote_username = if role == Role::Admin {
            config::get("remote_auth")
                .and_then(|v| v["username"].as_str().map(str::to_owned))
                .unwrap_or_default()
        } else {
            String::new()
        };
        self.dialogs.remote_auth_setup = true;
        self.remote_auth_error = None;
    }

    fn render_tv(&mut self, ui: &mut egui::Ui) {
        ui.label("Kijk Ziggo TV in een eigen WebView2-venster. Cookies, venstergrootte en -positie blijven bewaard.");
        let active = self.ziggo.as_ref().is_some();
        ui.colored_label(
            if active {
                Color32::from_rgb(22, 163, 74)
            } else {
                Color32::GRAY
            },
            if active { "● Actief" } else { "● Gestopt" },
        );
        if active {
            if self.action_button(ui, "Stop Ziggo TV", true).clicked() {
                if let Some(mut child) = self.ziggo.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                self.logger
                    .log("Ziggo TV-viewer gestopt.", LogLevel::Success);
            }
        } else if self.action_button(ui, "Start Ziggo TV", true).clicked() {
            match ziggo::start(&self.logger) {
                Ok(child) => self.ziggo = Some(child),
                Err(error) => self.show_error(error),
            }
        }
    }

    fn render_cameras(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let (active_count, total) = camera::camera_counts();
        ui.label("Live beveiligingsdashboard voor RTSP, ONVIF en Google Nest. Dubbelklik op een beeld voor solo-weergave; de streams blijven automatisch herverbinden.");
        ui.label(format!("{active_count} van {total} camera('s) actief"));
        ui.horizontal_wrapped(|ui| {
            if ui.button("Camera's beheren").clicked() {
                self.dialogs.cameras = true;
            }
            if self.cameras.active() {
                if ui.button("Stop dashboard").clicked() {
                    self.cameras.stop(&self.logger);
                    self.camera_textures.clear();
                    self.camera_solo = None;
                }
            } else if self.action_button(ui, "Start dashboard", true).clicked() {
                if let Err(error) = self.cameras.start(&self.logger) {
                    self.show_error(error);
                }
            }
            if ui.button("Opnames bekijken").clicked() {
                self.dialogs.recordings = true;
            }
        });
        if self.cameras.active() {
            let web_url = self.cameras.web_url.lock().expect("web url").clone();
            ui.horizontal_wrapped(|ui| {
                if web_url.is_some() {
                    if ui.button("Stop webviewer").clicked() {
                        self.cameras.stop_web(&self.logger);
                    }
                    if let Some(url) = web_url.clone() {
                        if ui.button("Open in browser").clicked() {
                            open::that(&url).ok();
                        }
                        if ui.button("Kopieer URL voor Nest Hub").clicked() {
                            self.copy(&url);
                        }
                    }
                } else if ui.button("Start webviewer").clicked() {
                    if let Err(error) = self.cameras.start_web(&self.logger) {
                        self.show_error(error);
                    }
                }
            });
            let streams = self.cameras.streams();
            if self.camera_solo.is_some_and(|index| index >= streams.len()) {
                self.camera_solo = None;
            }
            if self.camera_solo.is_some() && ui.button("Terug naar raster").clicked() {
                self.camera_solo = None;
            }
            let visible = streams
                .into_iter()
                .enumerate()
                .filter(|(index, _)| self.camera_solo.map(|solo| solo == *index).unwrap_or(true))
                .collect::<Vec<_>>();
            let columns = if self.camera_solo.is_some() {
                1
            } else {
                match self.cam_raster.as_str() {
                    "1x1" => 1,
                    "2x2" | "2+1" => 2,
                    "3x3" | "5+1" => 3,
                    "4x4" | "7+1" | "12+1" => 4,
                    "5x5" => 5,
                    "custom" => self.cam_columns.max(1) as usize,
                    _ if visible.len() <= 2 => visible.len().max(1),
                    _ => (visible.len() as f32).sqrt().ceil() as usize,
                }
            };
            egui::Grid::new("camera-grid")
                .num_columns(columns)
                .spacing([6.0, 6.0])
                .show(ui, |ui| {
                    for (position, (index, stream)) in visible.iter().enumerate() {
                        ui.vertical(|ui| {
                            if let Some(image) = stream.take_preview() {
                                if let Some(texture) = self.camera_textures.get_mut(index) {
                                    texture.set(image, egui::TextureOptions::LINEAR);
                                } else {
                                    let texture = ctx.load_texture(
                                        format!("camera-{index}"),
                                        image,
                                        egui::TextureOptions::LINEAR,
                                    );
                                    self.camera_textures.insert(*index, texture);
                                }
                            }
                            if let Some(texture) = self.camera_textures.get(index) {
                                let image_size = if self.camera_solo.is_some() {
                                    egui::vec2(900.0, 506.0)
                                } else {
                                    egui::vec2(320.0, 180.0)
                                };
                                if ui.image((texture.id(), image_size)).double_clicked() {
                                    self.camera_solo = Some(*index);
                                }
                            } else {
                                ui.label("Verbinden…");
                            }
                            ui.horizontal(|ui| {
                                ui.colored_label(
                                    if stream.alive.load(Ordering::Relaxed) {
                                        Color32::from_rgb(52, 211, 153)
                                    } else {
                                        Color32::from_rgb(245, 158, 11)
                                    },
                                    &stream.camera.naam,
                                );
                                let recording =
                                    stream.recording.lock().expect("recording").is_some();
                                if ui
                                    .button(if recording {
                                        "⏹ Stop opname"
                                    } else {
                                        "⏺ Opnemen"
                                    })
                                    .clicked()
                                {
                                    if let Err(error) =
                                        self.cameras.toggle_record(*index, &self.logger)
                                    {
                                        self.show_error(error);
                                    }
                                }
                            });
                        });
                        if (position + 1) % columns == 0 {
                            ui.end_row();
                        }
                    }
                });
        }
    }

    fn render_scripts(&mut self, ui: &mut egui::Ui) {
        ui.label("Kant-en-klare scripts van charlesderidder.nl. Downloads komen in Documenten\\CharlesOnderhoud\\scripts.");
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("script-category")
                .selected_text(if self.script_category.is_empty() {
                    "(geen bibliotheek)"
                } else {
                    &self.script_category
                })
                .show_ui(ui, |ui| {
                    compact_menu(ui.style_mut());
                    let categories = self
                        .script_manifest
                        .categorieen
                        .keys()
                        .cloned()
                        .collect::<Vec<_>>();
                    let mut changed = false;
                    for category in categories {
                        if ui
                            .selectable_value(
                                &mut self.script_category,
                                category.clone(),
                                &category,
                            )
                            .clicked()
                        {
                            self.script_selected = None;
                            changed = true;
                        }
                    }
                    if changed {
                        *self.script_preview.lock().expect("script preview") = String::new();
                    }
                });
            if self
                .action_button(ui, "Vernieuwen van server", !self.running())
                .clicked()
            {
                self.refresh_manifest = true;
                let logger = self.logger.clone();
                let running = self.running.clone();
                running.store(true, Ordering::Relaxed);
                thread::spawn(move || {
                    scripts::refresh(&logger);
                    running.store(false, Ordering::Relaxed);
                });
            }
            if ui.button("Open scriptmap").clicked() {
                open::that(scripts::directory()).ok();
            }
        });
        if self.refresh_manifest && !self.running() {
            self.refresh_manifest = false;
            self.script_manifest = scripts::load_cache();
            if self.script_category.is_empty() {
                self.script_category = self
                    .script_manifest
                    .categorieen
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_default();
            }
        }
        let entries = self
            .script_manifest
            .categorieen
            .get(&self.script_category)
            .cloned()
            .unwrap_or_default();
        egui::ScrollArea::vertical()
            .id_salt("scripts-list")
            .max_height(150.0)
            .show(ui, |ui| {
                for (index, entry) in entries.iter().enumerate() {
                    let description = if entry.beschrijving.is_empty() {
                        entry.naam.clone()
                    } else {
                        format!("{} — {}", entry.naam, entry.beschrijving)
                    };
                    if ui
                        .selectable_label(self.script_selected == Some(index), description)
                        .clicked()
                    {
                        self.script_selected = Some(index);
                        self.load_script_preview();
                    }
                }
            });
        ui.horizontal_wrapped(|ui| {
            if self
                .action_button(ui, "Download geselecteerde", !self.running())
                .clicked()
            {
                if let Some(entry) = self
                    .script_selected
                    .and_then(|index| entries.get(index))
                    .cloned()
                {
                    let category = self.script_category.clone();
                    self.start_action(move |logger| {
                        scripts::download(logger, &category, &entry);
                    });
                }
            }
            if self
                .action_button(ui, "Download hele categorie", !self.running())
                .clicked()
            {
                let category = self.script_category.clone();
                let entries = entries.clone();
                self.start_action(move |logger| {
                    for entry in entries {
                        scripts::download(logger, &category, &entry);
                    }
                });
            }
            if self
                .action_button(ui, "Synchroniseer alles", !self.running())
                .clicked()
            {
                self.refresh_manifest = true;
                self.start_action(|logger| {
                    scripts::synchronize(logger);
                });
            }
        });
        ui.heading("Inhoud van het geselecteerde script");
        egui::ScrollArea::vertical()
            .id_salt("script-preview")
            .max_height(180.0)
            .show(ui, |ui| {
                let preview = self.script_preview.lock().expect("script preview").clone();
                ui.add(
                    egui::TextEdit::multiline(&mut preview.clone())
                        .font(egui::TextStyle::Monospace)
                        .interactive(false)
                        .desired_width(f32::INFINITY),
                );
            });
        if ui.button("Kopieer inhoud").clicked() {
            let preview = self.script_preview.lock().expect("script preview").clone();
            if !preview.is_empty() && preview != "Laden…" {
                self.copy(&preview);
            }
        }
    }

    fn render_agenda(&mut self, ui: &mut egui::Ui) {
        ui.label("Agenda op basis van de Outlook ICS-link uit Instellingen.");
        ui.horizontal(|ui| {
            if ui.button("Vandaag").clicked() {
                self.agenda_year = Local::now().year();
                self.agenda_month = Local::now().month();
            }
            if ui.button("‹").clicked() {
                self.shift_month(-1);
            }
            if ui.button("›").clicked() {
                self.shift_month(1);
            }
            ui.heading(format!(
                "{} {}",
                dutch_month(self.agenda_month),
                self.agenda_year
            ));
            if ui.button("Verversen").clicked() {
                self.refresh_agenda();
            }
            if ui.button("Instellingen").clicked() {
                self.dialogs.settings = true;
            }
        });
        let events = self.agenda_events.lock().expect("agenda events").clone();
        let Some(first) = NaiveDate::from_ymd_opt(self.agenda_year, self.agenda_month, 1) else {
            return;
        };
        let offset = first.weekday().num_days_from_monday() as i64;
        let start = first - chrono::Duration::days(offset);
        let mut by_day: HashMap<NaiveDate, Vec<Event>> = HashMap::new();
        for event in events {
            by_day.entry(event.start.date()).or_default().push(event);
        }
        egui::Grid::new("agenda-grid")
            .num_columns(7)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                for day in ["ma", "di", "wo", "do", "vr", "za", "zo"] {
                    ui.strong(day);
                }
                ui.end_row();
                for row in 0..6 {
                    for column in 0..7 {
                        let date = start + chrono::Duration::days(row * 7 + column);
                        ui.vertical(|ui| {
                            let today = date == Local::now().date_naive();
                            let day_text =
                                RichText::new(date.day().to_string())
                                    .strong()
                                    .color(if today {
                                        Color32::from_rgb(13, 148, 136)
                                    } else if date.month() == self.agenda_month {
                                        ui.visuals().text_color()
                                    } else {
                                        Color32::GRAY
                                    });
                            ui.label(day_text);
                            if let Some(items) = by_day.get(&date) {
                                for event in items.iter().take(3) {
                                    ui.small(format!(
                                        "{} {}",
                                        event.summary,
                                        event.start.format("%H:%M")
                                    ));
                                }
                                if items.len() > 3 {
                                    ui.small(format!("+{} meer", items.len() - 3));
                                }
                            }
                            ui.add_space(48.0);
                        });
                    }
                    ui.end_row();
                }
            });
        ui.small(self.agenda_status.lock().expect("agenda status").as_str());
    }

    fn shift_month(&mut self, delta: i32) {
        let month = self.agenda_month as i32 + delta;
        if month < 1 {
            self.agenda_month = 12;
            self.agenda_year -= 1;
        } else if month > 12 {
            self.agenda_month = 1;
            self.agenda_year += 1;
        } else {
            self.agenda_month = month as u32;
        }
    }

    fn render_logs(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.small(RichText::new("LOGBOEK").strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Leeg log").clicked() {
                    self.logs.clear();
                }
                if ui.small_button("Kopieer").clicked() {
                    let text = self.logs.text();
                    self.copy(&text);
                }
                if ui.small_button("Exporteer").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .set_file_name("onderhoud.log")
                        .save_file()
                    {
                        match self.logger.export(&path) {
                            Ok(()) => self.logger.log(
                                format!("Log geëxporteerd naar {}", path.display()),
                                LogLevel::Success,
                            ),
                            Err(error) => self.show_error(error),
                        }
                    }
                }
            });
        });
        self.logs.show(ui);
    }

    fn schedule_task(&mut self) {
        let Some(exe) = std::env::current_exe().ok() else {
            return;
        };
        let executable = format!("\"{}\" --auto", exe.display());
        let mut arguments = vec![
            "/Create",
            "/TN",
            APP_NAME,
            "/TR",
            &executable,
            "/ST",
            "09:00",
            "/RL",
            "HIGHEST",
            "/F",
        ];
        let schedule_args = if self.schedule_daily {
            vec!["/SC", "DAILY"]
        } else {
            vec!["/SC", "WEEKLY", "/D", "MON"]
        };
        arguments.extend(schedule_args);
        self.start_schedule(arguments, true);
    }

    fn remove_schedule(&mut self) {
        self.start_schedule(vec!["/Delete", "/TN", APP_NAME, "/F"], false);
    }

    fn start_schedule(&mut self, args: Vec<&str>, create: bool) {
        if self.schedule_result.is_some() {
            return;
        }
        let args = args.into_iter().map(str::to_owned).collect::<Vec<_>>();
        let (tx, rx) = mpsc::channel();
        self.schedule_result = Some(rx);
        thread::spawn(move || {
            let mut output = Vec::new();
            let result =
                crate::process::run_stream("schtasks", &args, |line| output.push(line.to_owned()));
            let message = match result {
                Ok(0) if create => {
                    Ok("Geplande taak aangemaakt. Aanpassen kan via Taakplanner.".into())
                }
                Ok(0) => Ok("Geplande taak verwijderd.".into()),
                Ok(code) => Err(format!(
                    "Planning wijzigen mislukt (code {code}): {}",
                    output.join("\n")
                )),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(message);
        });
    }

    fn manual_download(&mut self) {
        if let Err(error) = open::that(updater::EXE_URL) {
            self.show_error(error);
        }
        self.dialogs.message = Some((
            APP_NAME.into(),
            "De download start in je browser. Sluit daarna de app en vervang de oude executable door het gedownloade bestand.".into(),
        ));
    }

    fn download_update(&mut self) {
        let Some((version, checksum)) = self.update_available.clone() else {
            self.check_update(false, &egui::Context::default());
            return;
        };
        let logger = self.logger.clone();
        let context = std::env::current_exe().ok();
        thread::spawn(
            move || match updater::download(&logger, checksum.as_deref()) {
                Ok(Some(path)) => {
                    if let Err(error) = updater::apply_and_restart(&logger, &path) {
                        logger.log(
                            format!("Update installeren mislukt: {error}"),
                            LogLevel::Error,
                        );
                    } else if let Some(exe) = context {
                        logger.log(
                            format!(
                                "Update v{version} voor {} wordt geïnstalleerd.",
                                exe.display()
                            ),
                            LogLevel::Success,
                        );
                        std::process::exit(0);
                    }
                }
                Ok(None) => {}
                Err(error) => logger.log(
                    format!("Update downloaden mislukt: {error}"),
                    LogLevel::Error,
                ),
            },
        );
    }

    fn render_dialogs(&mut self, ctx: &egui::Context) {
        let mut settings_open = self.dialogs.settings;
        egui::Window::new("Instellingen")
            .open(&mut settings_open)
            .resizable(true)
            .default_width(620.0)
            .show(ctx, |ui| self.render_settings_window(ui));
        self.dialogs.settings = settings_open;
        let mut cameras_open = self.dialogs.cameras;
        egui::Window::new("Camera-instellingen")
            .open(&mut cameras_open)
            .default_width(620.0)
            .show(ctx, |ui| self.render_camera_settings(ui));
        self.dialogs.cameras = cameras_open;
        let mut recordings_open = self.dialogs.recordings;
        egui::Window::new("Opnames")
            .open(&mut recordings_open)
            .default_width(680.0)
            .show(ctx, |ui| self.render_recordings(ui));
        self.dialogs.recordings = recordings_open;
        self.render_remote_auth_dialog(ctx);
        self.render_remote_pairing_dialog(ctx);
        egui::Window::new("Over CdR Toolkit")
            .open(&mut self.dialogs.about)
            .show(ctx, |ui| {
                ui.heading(format!("{APP_NAME} v{VERSION}"));
                ui.label("Toolkit voor onderhoud, updates, netwerktools, remote beheer, camera's en media.");
                ui.label("Alle beheeracties zijn beschikbaar via de menubalk.");
            });
        egui::Window::new("Versie informatie")
            .open(&mut self.dialogs.version)
            .show(ctx, |ui| {
                ui.label(format!("Applicatie: {APP_NAME}"));
                ui.label(format!("Versie: {VERSION}"));
                ui.label("Runtime: native Rust executable");
                ui.label(format!("Rust/buildtarget: {}", std::env::consts::ARCH));
            });
        egui::Window::new("Nieuw in deze versie")
            .open(&mut self.dialogs.whats_new)
            .show(ctx, |ui| {
                ui.label(format!("Nieuw in v{VERSION}"));
                ui.label("Compacter logboek en kortere uitklapmenu's.");
                ui.label("Snellere navigatie, ook bij duizenden logregels.");
                ui.label("Open de configuratiemap via Bestand.");
            });
        egui::Window::new("Google Nest — instructies")
            .open(&mut self.dialogs.nest_instructions)
            .show(ctx, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut nest::INSTRUCTIONS.to_owned())
                        .interactive(false),
                );
            });
        egui::Window::new("ONVIF — instructies")
            .open(&mut self.dialogs.onvif_instructions)
            .show(ctx, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut camera::ONVIF_INSTRUCTIONS.to_owned())
                        .interactive(false),
                );
            });
        if let Some((title, message)) = self.dialogs.message.clone() {
            let mut open = true;
            egui::Window::new(title)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(message);
                    if ui.button("Sluiten").clicked() {
                        self.dialogs.message = None;
                    }
                });
            if !open {
                self.dialogs.message = None;
            }
        }
    }

    fn render_remote_auth_dialog(&mut self, ctx: &egui::Context) {
        let mut open = self.dialogs.remote_auth_setup;
        let mut generate = false;
        let mut confirm = false;
        egui::Window::new("Remote-account en authenticator")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(390.0)
            .show(ctx, |ui| {
                ui.label("Stel een eigen account in. Gebruik een uniek wachtwoord van minimaal 12 tekens.");
                if let Some(error) = &self.remote_auth_error {
                    ui.colored_label(Color32::from_rgb(220, 38, 38), error);
                }
                if self.remote_setup_secret.is_none() {
                    if self.remote_role!=Role::Admin{
                        ui.horizontal(|ui|{
                            ui.radio_value(&mut self.remote_role,Role::Guest,"Gast");
                            ui.radio_value(&mut self.remote_role,Role::Support,"Ondersteuning");
                        });
                    }
                    ui.label("Gebruikersnaam");
                    ui.text_edit_singleline(&mut self.remote_username);
                    ui.label("Nieuw wachtwoord");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.remote_password)
                            .password(true)
                            .desired_width(f32::INFINITY),
                    );
                    ui.label("Herhaal wachtwoord");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.remote_password_confirmation)
                            .password(true)
                            .desired_width(f32::INFINITY),
                    );
                    if ui.button("Maak authenticator-QR-code").clicked() {
                        generate = true;
                    }
                } else {
                    ui.label("Scan deze QR-code in Google Authenticator, Microsoft Authenticator of een compatibele app.");
                    if let Some(texture) = &self.remote_setup_qr {
                        ui.add(egui::Image::new(texture).fit_to_exact_size(egui::vec2(220.0, 220.0)));
                    }
                    if let Some(secret) = &self.remote_setup_secret {
                        ui.label("Handmatige sleutel:");
                        ui.monospace(secret);
                    }
                    ui.label("Vul de actuele code uit je authenticator in om de koppeling te bevestigen.");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.remote_totp_code)
                            .hint_text("6-cijferige code")
                            .char_limit(6)
                            .desired_width(f32::INFINITY),
                    );
                    if ui.button("Bevestig en beveilig account").clicked() {
                        confirm = true;
                    }
                }
            });
        self.dialogs.remote_auth_setup = open;
        if !open {
            self.remote_setup_secret = None;
            self.remote_setup_hash = None;
            self.remote_setup_qr = None;
            self.remote_totp_code.clear();
            self.remote_password.clear();
            self.remote_password_confirmation.clear();
            self.remote_auth_error = None;
        }
        if generate {
            self.begin_remote_auth_setup(ctx);
        }
        if confirm {
            self.finish_remote_auth_setup();
        }
    }

    fn begin_remote_auth_setup(&mut self, ctx: &egui::Context) {
        let username = self.remote_username.trim();
        if access::extra_accounts()
            .iter()
            .any(|u| u["username"] == username)
            || (self.remote_role != Role::Admin
                && config::get("remote_auth").is_some_and(|u| u["username"] == username))
        {
            self.remote_auth_error = Some("Deze gebruikersnaam bestaat al.".into());
            return;
        }
        if username.chars().count() < 3 || username.chars().count() > 64 {
            self.remote_auth_error = Some("Gebruikersnaam moet 3 tot 64 tekens bevatten.".into());
            return;
        }
        if self.remote_password.chars().count() < 12
            || self.remote_password.chars().count() > 1024
            || self.remote_password.len() > 4096
        {
            self.remote_auth_error = Some("Wachtwoord moet minimaal 12 tekens bevatten.".into());
            return;
        }
        if self.remote_password != self.remote_password_confirmation {
            self.remote_auth_error = Some("De wachtwoorden komen niet overeen.".into());
            return;
        }
        let setup = (|| -> anyhow::Result<(String, String, TextureHandle)> {
            let password_hash = remote_auth::hash_password(&self.remote_password)?;
            let secret = remote_auth::generate_totp_secret();
            let uri = remote_auth::provisioning_uri(username, &secret);
            let texture = ctx.load_texture(
                "remote-auth-setup-qr",
                remote_auth::qr_image(&uri)?,
                egui::TextureOptions::NEAREST,
            );
            Ok((password_hash, secret, texture))
        })();
        match setup {
            Ok((password_hash, secret, texture)) => {
                self.remote_username = username.to_owned();
                self.remote_setup_hash = Some(password_hash);
                self.remote_setup_secret = Some(secret);
                self.remote_setup_qr = Some(texture);
                self.remote_password.clear();
                self.remote_password_confirmation.clear();
                self.remote_auth_error = None;
            }
            Err(error) => self.remote_auth_error = Some(error.to_string()),
        }
    }

    fn finish_remote_auth_setup(&mut self) {
        let (Some(secret), Some(password_hash)) = (
            self.remote_setup_secret.as_deref(),
            self.remote_setup_hash.as_deref(),
        ) else {
            self.remote_auth_error = Some("Maak eerst een authenticator-koppeling.".into());
            return;
        };
        if remote_auth::verify_totp(secret, self.remote_totp_code.trim()).is_none() {
            self.remote_auth_error = Some("De authenticatorcode is ongeldig.".into());
            return;
        }
        let save = crypto::encrypt(secret).and_then(|encrypted_secret| {
            let account = json!({
                "username":self.remote_username,
                "password_hash":password_hash,
                "totp_secret":encrypted_secret,
                "role":self.remote_role
            });
            if self.remote_role == Role::Admin {
                config::set("remote_auth", account)
            } else {
                let mut users = access::extra_accounts();
                users.push(account);
                access::store_accounts(users)
            }
        });
        match save {
            Ok(()) => {
                if self.remote.active() {
                    self.remote.stop(&self.logger);
                }
                self.remote_account_configured = true;
                if let Err(error) = config::remove("remote_wachtwoord") {
                    self.logger.log(
                        format!(
                            "Oude remote-wachtwoordinstelling kon niet worden verwijderd: {error}"
                        ),
                        LogLevel::Warning,
                    );
                }
                self.remote_setup_secret = None;
                self.remote_setup_hash = None;
                self.remote_setup_qr = None;
                self.remote_totp_code.clear();
                self.remote_auth_error = None;
                self.dialogs.remote_auth_setup = false;
                self.logger.log(
                    "Remote-account en authenticator-2FA ingesteld.",
                    LogLevel::Success,
                );
            }
            Err(error) => self.remote_auth_error = Some(error.to_string()),
        }
    }

    fn render_remote_pairing_dialog(&mut self, ctx: &egui::Context) {
        if !self.dialogs.remote_pairing {
            return;
        }
        let Some(url) = self.remote.lan_url.clone() else {
            self.dialogs.remote_pairing = false;
            return;
        };
        if self.remote_pairing_qr.is_none() {
            match remote_auth::qr_image(&url) {
                Ok(image) => {
                    self.remote_pairing_qr = Some(ctx.load_texture(
                        "remote-pairing-qr",
                        image,
                        egui::TextureOptions::NEAREST,
                    ));
                }
                Err(error) => {
                    self.show_error(error);
                    self.dialogs.remote_pairing = false;
                    return;
                }
            }
        }
        let mut open = self.dialogs.remote_pairing;
        egui::Window::new("Koppel iPad / browser")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label("Scan de code op hetzelfde netwerk en open de link in Safari.");
                if let Some(texture) = &self.remote_pairing_qr {
                    ui.add(egui::Image::new(texture).fit_to_exact_size(egui::vec2(240.0, 240.0)));
                }
                ui.monospace(&url);
                ui.label("Log daarna in met je account en authenticatorcode.");
            });
        self.dialogs.remote_pairing = open;
    }

    fn render_settings_window(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().max_height(650.0).show(ui, |ui| {
            ui.heading("Algemeen");
            ui.checkbox(&mut self.auto_reboot, "Automatisch herstarten indien nodig (na Windows Updates)");
            ui.checkbox(&mut self.topmost, "Vensters altijd op voorgrond (Ziggo TV & cameradashboard)");
            ui.small("Instellingen, scripts, opnames en logs staan in Documenten\\CharlesOnderhoud. Remote-wachtwoorden worden gehasht; geheimen zoals authenticator-sleutels worden met Windows DPAPI beschermd.");
            ui.separator();
            ui.heading("Office agenda");
            ui.label("Outlook ICS-link (delen/publiceren)");
            ui.text_edit_singleline(&mut self.office_ics);
            if ui.button("Opslaan en agenda openen").clicked() {
                self.save_settings();
                self.set_page(Page::Agenda);
            }
            ui.separator();
            ui.heading("Remote desktop");
            ui.label("Externe toegang vereist een gebruikersnaam, wachtwoord en een authenticatorcode.");
            ui.colored_label(
                if self.remote_account_configured {
                    Color32::from_rgb(22, 163, 74)
                } else {
                    Color32::from_rgb(217, 119, 6)
                },
                if self.remote_account_configured {
                    "Account en 2FA ingesteld"
                } else {
                    "Account nog niet ingesteld"
                },
            );
            if ui.button("Account / authenticator instellen").clicked() {
                self.open_remote_setup(Role::Admin);
            }
            ui.small("Automatische UPnP-poortopening is uitgeschakeld. Gebruik voor toegang buiten je netwerk een VPN.");
            ui.separator();
            ui.heading("Automatisering");
            ui.checkbox(&mut self.schedule_daily, "Dagelijks om 09:00 (uit = wekelijks maandag)");
            ui.horizontal(|ui| {
                if ui.button("Plan automatisch").clicked() {
                    self.schedule_task();
                }
                if ui.button("Verwijder planning").clicked() {
                    self.remove_schedule();
                }
            });
            ui.separator();
            ui.heading("Logboek");
            ui.horizontal(|ui| {
                if ui.button("Open logmap").clicked() {
                    open::that(self.logger.path.parent().unwrap_or(&self.logger.path)).ok();
                }
                if ui.button("Leeg UI-log").clicked() {
                    self.logs.clear();
                }
            });
            ui.separator();
            ui.heading("Herstel");
            ui.horizontal(|ui| {
                if ui.button("Herstel Winget").clicked() {
                    self.start_action(|logger| {
                        maintenance::repair_winget(logger);
                    });
                }
                if ui.button("Herstel Windows Update").clicked() {
                    self.start_action(|logger| {
                        maintenance::repair_windows_update(logger);
                    });
                }
            });
            ui.separator();
            ui.heading("Applicatie");
            ui.label(format!("{APP_NAME} • versie {VERSION}"));
            if ui.button("Instellingen opslaan").clicked() {
                self.save_settings();
            }
        });
    }

    fn render_camera_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Camera's");
        let mut cameras = camera::cameras();
        egui::ScrollArea::vertical()
            .id_salt("camera-settings-list")
            .max_height(140.0)
            .show(ui, |ui| {
                for (index, camera) in cameras.iter().enumerate() {
                    let label = format!(
                        "{}{} — {}",
                        camera.naam,
                        if camera.aan { "" } else { " [UIT]" },
                        camera.display()
                    );
                    if ui
                        .selectable_label(self.selected_camera == Some(index), label)
                        .clicked()
                    {
                        self.selected_camera = Some(index);
                        self.camera_name = camera.naam.clone();
                        self.camera_url = camera.url.clone();
                        self.camera_type = camera.camera_type.clone();
                        self.camera_ip = camera.ip.clone();
                        self.camera_port = camera.poort.to_string();
                        self.camera_username = camera.gebruiker.clone();
                        self.camera_password = camera.wachtwoord.clone();
                    }
                }
            });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Aan/Uit").clicked() {
                if let Some(index) = self.selected_camera {
                    if let Some(camera) = cameras.get_mut(index) {
                        camera.aan = !camera.aan;
                        camera::save_cameras(&cameras).ok();
                    }
                }
            }
            if ui.button("▲ Omhoog").clicked() {
                if let Some(index) = self.selected_camera {
                    if index > 0 {
                        cameras.swap(index, index - 1);
                        self.selected_camera = Some(index - 1);
                        camera::save_cameras(&cameras).ok();
                    }
                }
            }
            if ui.button("▼ Omlaag").clicked() {
                if let Some(index) = self.selected_camera {
                    if index + 1 < cameras.len() {
                        cameras.swap(index, index + 1);
                        self.selected_camera = Some(index + 1);
                        camera::save_cameras(&cameras).ok();
                    }
                }
            }
            if ui.button("Verwijder").clicked() {
                if let Some(index) = self.selected_camera {
                    if index < cameras.len() {
                        cameras.remove(index);
                        self.selected_camera = None;
                        camera::save_cameras(&cameras).ok();
                    }
                }
            }
        });
        ui.separator();
        ui.heading("Toevoegen / bewerken");
        ui.horizontal(|ui| {
            ui.label("Naam");
            ui.text_edit_singleline(&mut self.camera_name);
        });
        egui::ComboBox::from_id_salt("camera-type")
            .selected_text(&self.camera_type)
            .show_ui(ui, |ui| {
                compact_menu(ui.style_mut());
                ui.selectable_value(&mut self.camera_type, "rtsp".into(), "RTSP");
                ui.selectable_value(&mut self.camera_type, "onvif".into(), "ONVIF");
            });
        if self.camera_type == "rtsp" {
            ui.text_edit_singleline(&mut self.camera_url);
            ui.small("RTSP-URL, bijv. rtsp://gebruiker:wachtwoord@IP:8554/live0");
        } else {
            ui.horizontal(|ui| {
                ui.label("IP");
                ui.text_edit_singleline(&mut self.camera_ip);
                ui.label("Poort");
                ui.add(egui::TextEdit::singleline(&mut self.camera_port).desired_width(60.0));
            });
            ui.horizontal(|ui| {
                ui.label("Gebruiker");
                ui.text_edit_singleline(&mut self.camera_username);
                ui.label("Wachtwoord");
                ui.add(egui::TextEdit::singleline(&mut self.camera_password).password(true));
            });
            if ui.small_button("ONVIF-instructies").clicked() {
                self.dialogs.onvif_instructions = true;
            }
        }
        ui.horizontal(|ui| {
            if ui.button("Nieuwe camera").clicked() {
                self.selected_camera = None;
                self.camera_name.clear();
                self.camera_url.clear();
                self.camera_type = "rtsp".into();
            }
            if ui.button("Opslaan").clicked() {
                if self.camera_type == "rtsp"
                    && !self.camera_url.to_lowercase().starts_with("rtsp://")
                {
                    self.show_error("De URL moet met rtsp:// beginnen.");
                } else {
                    let camera = Camera {
                        naam: if self.camera_name.is_empty() {
                            self.camera_url.clone()
                        } else {
                            self.camera_name.clone()
                        },
                        url: self.camera_url.clone(),
                        camera_type: self.camera_type.clone(),
                        device_id: String::new(),
                        aan: true,
                        ip: self.camera_ip.clone(),
                        poort: self.camera_port.parse().unwrap_or(80),
                        gebruiker: self.camera_username.clone(),
                        wachtwoord: self.camera_password.clone(),
                    };
                    if let Some(index) = self.selected_camera {
                        if let Some(existing) = cameras.get_mut(index) {
                            *existing = camera;
                        } else {
                            cameras.push(camera);
                        }
                    } else {
                        cameras.push(camera);
                    }
                    if let Err(error) = camera::save_cameras(&cameras) {
                        self.show_error(error);
                    } else {
                        self.logger.log("Camera opgeslagen.", LogLevel::Success);
                    }
                }
            }
        });
        ui.label("Meerdere RTSP-streams importeren (één per regel: naam,rtsp://…):");
        ui.text_edit_multiline(&mut self.camera_import);
        if ui.button("Importeer").clicked() {
            let mut imported = 0;
            for line in self
                .camera_import
                .lines()
                .filter(|line| !line.trim().is_empty())
            {
                let (name, url) = if line.trim().to_lowercase().starts_with("rtsp://") {
                    (String::new(), line.trim())
                } else if let Some((name, url)) = line.split_once(',') {
                    (name.trim().to_owned(), url.trim())
                } else {
                    continue;
                };
                if url.to_lowercase().starts_with("rtsp://") {
                    cameras.push(Camera {
                        naam: if name.is_empty() { url.into() } else { name },
                        url: url.into(),
                        camera_type: "rtsp".into(),
                        device_id: String::new(),
                        aan: true,
                        ip: String::new(),
                        poort: 80,
                        gebruiker: String::new(),
                        wachtwoord: String::new(),
                    });
                    imported += 1;
                }
            }
            camera::save_cameras(&cameras).ok();
            self.camera_import.clear();
            self.logger.log(
                format!("{imported} stream(s) geïmporteerd."),
                LogLevel::Success,
            );
        }
        ui.separator();
        ui.heading("Rasterweergave");
        egui::ComboBox::from_id_salt("raster")
            .selected_text(&self.cam_raster)
            .show_ui(ui, |ui| {
                compact_menu(ui.style_mut());
                for (key, label) in camera::RASTER_TEMPLATES {
                    ui.selectable_value(&mut self.cam_raster, key.into(), label);
                }
            });
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut self.cam_rows)
                    .range(1..=8)
                    .prefix("rijen: "),
            );
            ui.add(
                egui::DragValue::new(&mut self.cam_columns)
                    .range(1..=8)
                    .prefix("kolommen: "),
            );
            if ui.button("Toepassen").clicked() {
                camera::set_raster(&self.cam_raster, self.cam_rows, self.cam_columns).ok();
            }
        });
        ui.separator();
        ui.heading("Google Nest camera's");
        ui.text_edit_singleline(&mut self.nest_client_id);
        ui.add(egui::TextEdit::singleline(&mut self.nest_client_secret).password(true));
        ui.text_edit_singleline(&mut self.nest_project_id);
        let connected = nest::config().connected();
        ui.colored_label(
            if connected {
                Color32::from_rgb(22, 163, 74)
            } else {
                Color32::GRAY
            },
            if connected {
                "● Gekoppeld"
            } else {
                "● Niet gekoppeld"
            },
        );
        ui.horizontal_wrapped(|ui| {
            if ui.button("Opslaan").clicked() {
                if let Err(error) = nest::save_config(
                    &self.nest_client_id,
                    &self.nest_client_secret,
                    &self.nest_project_id,
                    None,
                ) {
                    self.show_error(error);
                }
            }
            if ui.button("Inloggen met Google").clicked() {
                if nest::save_config(
                    &self.nest_client_id,
                    &self.nest_client_secret,
                    &self.nest_project_id,
                    None,
                )
                .is_ok()
                {
                    self.start_action(|logger| {
                        if let Err(error) = nest::login(logger) {
                            logger.log(format!("Google-login mislukt: {error}"), LogLevel::Error);
                        }
                    });
                }
            }
            if ui.button("Camera's ophalen").clicked() {
                match nest::cameras() {
                    Ok(found) => {
                        let existing: std::collections::HashSet<_> = cameras
                            .iter()
                            .map(|camera| camera.device_id.clone())
                            .collect();
                        let mut added = 0;
                        for found in found {
                            if !existing.contains(&found.device_id) {
                                cameras.push(Camera {
                                    naam: found.name,
                                    url: String::new(),
                                    camera_type: "nest".into(),
                                    device_id: found.device_id,
                                    aan: true,
                                    ip: String::new(),
                                    poort: 80,
                                    gebruiker: String::new(),
                                    wachtwoord: String::new(),
                                });
                                added += 1;
                            }
                        }
                        camera::save_cameras(&cameras).ok();
                        self.logger.log(
                            format!("{added} Nest-camera('s) toegevoegd."),
                            LogLevel::Success,
                        );
                    }
                    Err(error) => self.show_error(error),
                }
            }
            if ui.button("Ontkoppelen").clicked() {
                nest::disconnect().ok();
                self.logger
                    .log("Google Nest ontkoppeld.", LogLevel::Success);
            }
            if ui.button("Instructies").clicked() {
                self.dialogs.nest_instructions = true;
            }
        });
    }

    fn render_recordings(&mut self, ui: &mut egui::Ui) {
        let recordings = camera::recordings();
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                for (index, path) in recordings.iter().enumerate() {
                    let size = path.metadata().map(|metadata| metadata.len()).unwrap_or(0);
                    if ui
                        .selectable_label(
                            self.recording_selected == Some(index),
                            format!(
                                "{} — {:.1} MB",
                                path.file_name().unwrap_or_default().to_string_lossy(),
                                size as f64 / 1_048_576.0
                            ),
                        )
                        .clicked()
                    {
                        self.recording_selected = Some(index);
                    }
                }
            });
        ui.horizontal_wrapped(|ui| {
            if ui.button("Openen / afspelen").clicked() {
                if let Some(path) = self
                    .recording_selected
                    .and_then(|index| recordings.get(index))
                {
                    open::that(path).ok();
                }
            }
            if ui.button("Kopieer naar…").clicked() {
                if let Some(path) = self
                    .recording_selected
                    .and_then(|index| recordings.get(index))
                {
                    if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                        if let Some(name) = path.file_name() {
                            std::fs::copy(path, folder.join(name)).ok();
                        }
                    }
                }
            }
            if ui.button("Verkenner").clicked() {
                if let Some(path) = self
                    .recording_selected
                    .and_then(|index| recordings.get(index))
                {
                    crate::process::hidden_command("explorer")
                        .args(["/select,", &path.display().to_string()])
                        .spawn()
                        .ok();
                }
            }
            if ui.button("Verwijderen").clicked() {
                if let Some(path) = self
                    .recording_selected
                    .and_then(|index| recordings.get(index))
                {
                    std::fs::remove_file(path).ok();
                    self.recording_selected = None;
                }
            }
            if ui.button("Open opname-map").clicked() {
                open::that(camera::recording_dir()).ok();
            }
        });
    }
}

impl eframe::App for ToolkitApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.running() && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialogs.message = Some((
                APP_NAME.into(),
                "Er lopen nog taken. Wacht tot deze klaar zijn.".into(),
            ));
        }
        self.poll_state(ctx);
        let palette = self.palette();
        egui::TopBottomPanel::top("menu")
            .frame(
                egui::Frame::NONE
                    .fill(palette.surface)
                    .stroke(Stroke::new(1.0_f32, palette.border))
                    .inner_margin(egui::Margin::symmetric(10, 4)),
            )
            .show(ctx, |ui| self.render_menu(ctx, ui));
        egui::SidePanel::left("navigation")
            .resizable(false)
            .exact_width(225.0)
            .frame(
                egui::Frame::NONE
                    .fill(palette.sidebar)
                    .stroke(Stroke::new(1.0_f32, palette.sidebar))
                    .inner_margin(egui::Margin::symmetric(14, 10)),
            )
            .show(ctx, |ui| self.render_navigation(ui));
        egui::TopBottomPanel::bottom("log")
            .resizable(true)
            .min_height(150.0)
            .default_height(210.0)
            .frame(
                egui::Frame::NONE
                    .fill(palette.surface)
                    .stroke(Stroke::new(1.0_f32, palette.border))
                    .inner_margin(egui::Margin::symmetric(14, 10)),
            )
            .show(ctx, |ui| self.render_logs(ui));
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(palette.app_bg)
                    .inner_margin(egui::Margin::symmetric(20, 14)),
            )
            .show(ctx, |ui| {
                self.render_header(ui);
                ui.separator();
                self.render_statuses(ui);
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.render_page(ctx, ui));
            });
        self.render_dialogs(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.cameras.stop(&self.logger);
        if self.remote.active() {
            self.remote.stop(&self.logger);
        }
        if let Some(mut child) = self.ziggo.take() {
            let _ = child.kill();
        }
    }
}

fn task_index(task: Task) -> usize {
    match task {
        Task::Winget => 0,
        Task::Windows => 1,
        Task::Drivers => 2,
        Task::Cleanup => 3,
    }
}

fn dutch_month(month: u32) -> &'static str {
    [
        "januari",
        "februari",
        "maart",
        "april",
        "mei",
        "juni",
        "juli",
        "augustus",
        "september",
        "oktober",
        "november",
        "december",
    ][(month.saturating_sub(1) as usize).min(11)]
}
