pub mod access;
use access::{Role, Session};
mod transfers;
mod video;
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageFormat, RgbaImage};
use rand::Rng;
use screenshots::Screen;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
use url::Url;

use crate::logger::{LogLevel, Logger};
use crate::process::run_quiet;
use crate::remote_auth;
use crate::upnp;

pub const PORT: u16 = 8765;

#[derive(Clone, Debug, Default)]
struct Segment {
    x: u32,
    width: u32,
    height: u32,
    absolute_x: i32,
    absolute_y: i32,
}

#[derive(Clone, Debug)]
struct View {
    segments: Vec<Segment>,
    width: u32,
    height: u32,
}

struct RemoteState {
    stop: AtomicBool,
    accounts: HashMap<String, (RemoteCredentials, Role)>,
    sessions: Mutex<HashMap<String, Session>>,
    last_totp_step: Mutex<HashMap<String, u64>>,
    login_attempts: Mutex<VecDeque<Instant>>,
    monitor: Mutex<Option<Vec<usize>>>,
    transfers: transfers::Transfers,
    video: video::Video,
    frame: Mutex<Vec<u8>>,
    frame_sequence: AtomicU64,
    jpeg_quality: AtomicUsize,
    audio_enabled: AtomicBool,
    audio_last_request: Mutex<Instant>,
    audio_sequence: AtomicU64,
    audio_chunks: Mutex<VecDeque<(u64, Vec<u8>)>>,
    audio_error: Mutex<Option<String>>,
    view: Mutex<View>,
    original_resolution: Mutex<Option<(u32, u32)>>,
    log: Logger,
}

#[derive(Clone)]
pub struct RemoteCredentials {
    pub username: String,
    pub password_hash: String,
    pub totp_secret: String,
}

impl RemoteState {
    fn authorized(&self, request: &Request) -> Option<Session> {
        let token = cookie_token(request)?;
        let now = Instant::now();
        let mut sessions = self.sessions.lock().expect("remote sessions");
        sessions.retain(|_, s| s.expires > now);
        let authorized = sessions.get_mut(token).map(|s| {
            s.seen = now;
            s.clone()
        });
        if sessions.is_empty() {
            self.audio_enabled.store(false, Ordering::Relaxed);
        }
        authorized
    }

    fn begin_login_attempt(&self) -> bool {
        let mut attempts = self.login_attempts.lock().expect("remote login attempts");
        attempts.retain(|attempt| attempt.elapsed() < Duration::from_secs(300));
        if attempts.len() >= 5 {
            return false;
        }
        attempts.push_back(Instant::now());
        true
    }

    fn clear_login_attempts(&self) {
        self.login_attempts
            .lock()
            .expect("remote login attempts")
            .clear();
    }

    fn note_audio_request(&self) {
        *self
            .audio_last_request
            .lock()
            .expect("remote audio activity") = Instant::now();
    }

    fn audio_client_recently_active(&self) -> bool {
        self.audio_last_request
            .lock()
            .expect("remote audio activity")
            .elapsed()
            < Duration::from_secs(15)
    }
}

pub struct RemoteServer {
    state: Option<Arc<RemoteState>>,
    server_thread: Option<JoinHandle<()>>,
    pub lan_url: Option<String>,
}

impl Default for RemoteServer {
    fn default() -> Self {
        Self::new()
    }
}

impl RemoteServer {
    pub fn new() -> Self {
        Self {
            state: None,
            server_thread: None,
            lan_url: None,
        }
    }

    pub fn active(&self) -> bool {
        self.state.is_some()
    }

    pub fn start(&mut self, credentials: RemoteCredentials, log: &Logger) -> Result<()> {
        if self.active() {
            log.log("Remote-webserver draait al.", LogLevel::Warning);
            return Ok(());
        }
        let state = Arc::new(RemoteState {
            stop: AtomicBool::new(false),
            accounts: access::accounts(credentials),
            sessions: Mutex::new(HashMap::new()),
            last_totp_step: Mutex::new(HashMap::new()),
            login_attempts: Mutex::new(VecDeque::new()),
            monitor: Mutex::new(None),
            transfers: Default::default(),
            video: Default::default(),
            frame: Mutex::new(Vec::new()),
            frame_sequence: AtomicU64::new(0),
            jpeg_quality: AtomicUsize::new(55),
            audio_enabled: AtomicBool::new(false),
            audio_last_request: Mutex::new(Instant::now()),
            audio_sequence: AtomicU64::new(0),
            audio_chunks: Mutex::new(VecDeque::new()),
            audio_error: Mutex::new(None),
            view: Mutex::new(View {
                segments: Vec::new(),
                width: 1,
                height: 1,
            }),
            original_resolution: Mutex::new(None),
            log: log.clone(),
        });
        let server = Server::http(("0.0.0.0", PORT)).map_err(|error| {
            anyhow::anyhow!(
                "Kan remote-poort {PORT} niet openen; mogelijk gebruikt een andere app deze poort: {error}"
            )
        })?;
        let request_state = state.clone();
        let active_requests = Arc::new(AtomicUsize::new(0));
        let request_slots = active_requests.clone();
        let server_thread = thread::spawn(move || {
            while !request_state.stop.load(Ordering::Relaxed) {
                let Ok(Some(request)) = server.recv_timeout(Duration::from_millis(100)) else {
                    continue;
                };
                if reserve_request_slot(&request_slots) {
                    let request_state = request_state.clone();
                    let request_slots = request_slots.clone();
                    thread::spawn(move || {
                        handle_request(request, &request_state);
                        request_slots.fetch_sub(1, Ordering::Relaxed);
                    });
                } else {
                    respond(request, Response::empty(503));
                }
            }
        });
        let capture_state = state.clone();
        let capture_log = log.clone();
        thread::spawn(move || capture_loop(capture_state, capture_log));
        let audio_state = state.clone();
        let audio_log = log.clone();
        thread::spawn(move || audio_capture_loop(audio_state, audio_log));
        self.state = Some(state);
        self.server_thread = Some(server_thread);
        firewall(true);
        self.lan_url = Some(format!("http://{}:{PORT}", upnp::local_ip()));
        log.log(
            format!("Remote-webserver actief op poort {PORT}; automatische UPnP-poortopening is uitgeschakeld."),
            LogLevel::Success,
        );
        Ok(())
    }

    pub fn stop(&mut self, log: &Logger) {
        if let Some(state) = &self.state {
            state.stop.store(true, Ordering::Relaxed);
        }
        if let Some(server_thread) = self.server_thread.take()
            && server_thread.join().is_err()
        {
            log.log(
                "De remote-webserverthread is onverwacht beëindigd.",
                LogLevel::Error,
            );
        }
        if let Some(state) = &self.state {
            if let Some(original) = state.original_resolution.lock().expect("resolution").take()
                && !set_resolution(original)
            {
                log.log(
                    "De oorspronkelijke schermresolutie kon niet worden hersteld.",
                    LogLevel::Warning,
                );
            }
        }
        self.state = None;
        self.lan_url = None;
        firewall(false);
        log.log("Remote-webserver gestopt.", LogLevel::Success);
    }
}

fn toggle_monitor_selection(
    selection: &mut Option<Vec<usize>>,
    index: usize,
    monitor_count: usize,
) {
    if index >= monitor_count {
        return;
    }
    let mut selected = selection.take().unwrap_or_default();
    if selected.contains(&index) {
        selected.retain(|value| *value != index);
    } else if selected.len() < 5 {
        selected.push(index);
        selected.sort_unstable();
    }
    *selection = if selected.is_empty() {
        None
    } else {
        Some(selected)
    };
}

#[cfg(test)]
mod monitor_selection_tests {
    use super::toggle_monitor_selection;

    #[test]
    fn keeps_previously_selected_monitors_when_another_is_added() {
        let mut selected = None;
        toggle_monitor_selection(&mut selected, 0, 2);
        toggle_monitor_selection(&mut selected, 1, 2);
        assert_eq!(selected, Some(vec![0, 1]));
    }
}

fn handle_request(mut request: Request, state: &Arc<RemoteState>) {
    let method = request.method().clone();
    let path = request.url().split('?').next().unwrap_or("/");
    if path == "/login" && method == Method::Post {
        let accepts_json = request.headers().iter().any(|header| {
            header.field.equiv("Accept") && header.value.as_str().contains("application/json")
        });
        if !same_origin(&request) {
            respond(request, Response::empty(403));
            return;
        }
        if !state.begin_login_attempt() {
            respond(request, login_error_response(accepts_json, 429));
            return;
        }
        let mut body = String::new();
        let _ = request.as_reader().take(4096).read_to_string(&mut body);
        let mut username = String::new();
        let mut password = String::new();
        let mut code = String::new();
        for (key, value) in url::form_urlencoded::parse(body.as_bytes()) {
            match key.as_ref() {
                "user" => username = value.into_owned(),
                "pw" => password = value.into_owned(),
                "otp" => code = value.into_owned(),
                _ => {}
            }
        }
        let account = state.accounts.get(&username);
        let (credentials, role) =
            account.unwrap_or_else(|| state.accounts.values().next().unwrap());
        let valid_password = remote_auth::verify_password(&credentials.password_hash, &password);
        let verified_step = remote_auth::verify_totp(&credentials.totp_secret, &code);
        let valid_user = account.is_some();
        let mut last_step = state.last_totp_step.lock().expect("remote TOTP step");
        if valid_user
            && valid_password
            && let Some(step) = verified_step
            && last_step
                .get(&username)
                .is_none_or(|previous| step > *previous)
        {
            last_step.insert(username.clone(), step);
            drop(last_step);
            state.clear_login_attempts();
            let token = random_token();
            let mut sessions = state.sessions.lock().expect("remote sessions");
            let now = Instant::now();
            sessions.retain(|_, s| s.expires > now);
            if sessions.len() >= 16
                && let Some(oldest) = sessions
                    .iter()
                    .min_by_key(|(_, s)| s.expires)
                    .map(|(token, _)| token.clone())
            {
                sessions.remove(&oldest);
            }
            sessions.insert(token.clone(), Session::new(username, *role, &request));
            drop(sessions);
            // Switch before responding, so the page that loads next already shows Full HD.
            if *role != Role::Guest {
                apply_default_resolution(state);
            }
            respond(request, login_success_response(accepts_json, &token));
        } else {
            drop(last_step);
            respond(request, login_error_response(accepts_json, 401));
        }
        return;
    }
    if path == "/logout" {
        if state.authorized(&request).is_none() {
            respond(request, login_response(false, 200));
            return;
        }
        if let Some(token) = cookie_token(&request) {
            let mut sessions = state.sessions.lock().expect("remote sessions");
            sessions.remove(token);
            if sessions.is_empty() {
                state.audio_enabled.store(false, Ordering::Relaxed);
            }
        }
        respond(
            request,
            Response::empty(303)
                .with_header(header("Location: /"))
                .with_header(header(
                    "Set-Cookie: token=; Max-Age=0; HttpOnly; SameSite=Strict",
                )),
        );
        return;
    }
    if path == "/manifest.webmanifest" {
        respond(
            request,
            Response::from_string(include_str!("remote/manifest.webmanifest"))
                .with_header(header("Content-Type: application/manifest+json")),
        );
        return;
    }
    if path == "/icon.png" {
        respond(
            request,
            Response::from_data(include_bytes!("remote/icon.png").to_vec())
                .with_header(header("Content-Type: image/png")),
        );
        return;
    }
    let Some(session) = state.authorized(&request) else {
        if path == "/" {
            respond(request, login_response(false, 200))
        } else {
            respond(request, Response::empty(401))
        }
        return;
    };
    if !session.role.permits(path) {
        respond(request, Response::empty(403));
        return;
    }
    if method == Method::Post && !same_origin(&request) {
        respond(request, Response::empty(403));
        return;
    }
    match (method, path) {
        (Method::Get, "/sessions") => respond(
            request,
            json_response(
                serde_json::json!({"current":session.id,"sessions":state.sessions_list()}),
            ),
        ),
        (Method::Post, "/sessions") => {
            let value = read_json(&mut request).unwrap_or_default();
            if let Some(id) = value["id"].as_str() {
                state.revoke(id);
            }
            respond(request, Response::empty(204))
        }
        (Method::Get, "/computers") => respond(
            request,
            json_response(serde_json::json!(access::computers())),
        ),
        (Method::Post, "/computers") => {
            let value = read_json(&mut request).unwrap_or_default();
            let result = serde_json::from_value(value["pc"].clone())
                .map_err(anyhow::Error::from)
                .and_then(|pc| access::manage_computer(value["action"].as_str().unwrap_or(""), pc));
            match result {
                Ok(()) => respond(request, json_response(serde_json::json!({"ok":true}))),
                Err(error) => respond(
                    request,
                    json_response(serde_json::json!({"fout":error.to_string()}))
                        .with_status_code(400),
                ),
            }
        }
        (Method::Get, "/") => {
            let safari = request
                .headers()
                .iter()
                .find(|header| header.field.equiv("User-Agent"))
                .is_some_and(|header| is_safari_browser(header.value.as_str()));
            respond(
                request,
                string_html_response(remote_page(safari, session.role)),
            );
        }
        (Method::Post, "/rtc") => match video::answer(state.clone(), &mut request) {
            Ok(answer) => respond(request, json_response(serde_json::json!(answer))),
            Err(_) => respond(request, Response::empty(400)),
        },
        (Method::Get, "/screen.jpg") => {
            state.video.request_jpeg();
            let frame = state.frame.lock().expect("remote frame").clone();
            respond(
                request,
                Response::from_data(frame)
                    .with_header(header("Content-Type: image/jpeg"))
                    .with_header(header("Cache-Control: no-cache, no-store")),
            );
        }
        (Method::Get, "/stream.mjpg") => {
            let token = cookie_token(&request).unwrap_or_default().to_owned();
            respond(
                request,
                Response::new(
                    StatusCode(200),
                    vec![header(
                        "Content-Type: multipart/x-mixed-replace; boundary=frame",
                    )],
                    FrameStream::new(state.clone(), token),
                    None,
                    None,
                ),
            );
        }
        (Method::Get, "/stats") => {
            let view = state.view.lock().expect("view");
            respond(
                request,
                json_response(serde_json::json!({
                    "encoder": *state.video.encoder.lock().unwrap(),
                    "bytes":state.video.bytes.load(Ordering::Relaxed),
                    "sequence": state.frame_sequence.load(Ordering::Acquire),
                    "width": view.width,
                    "height": view.height,
                    "quality": state.jpeg_quality.load(Ordering::Relaxed)
                })),
            );
        }
        (Method::Post, "/quality") => {
            let value = read_json(&mut request).unwrap_or_else(|_| serde_json::json!({}));
            let quality = value.get("quality").and_then(|value| value.as_u64());
            if let Some(quality @ (35 | 55 | 75)) = quality {
                state
                    .jpeg_quality
                    .store(quality as usize, Ordering::Relaxed);
                respond(request, json_response(serde_json::json!({"ok": true})));
            } else {
                respond(
                    request,
                    json_response(serde_json::json!({"fout": "Kies een geldige beeldkwaliteit."}))
                        .with_status_code(400),
                );
            }
        }
        (Method::Get, "/audio/state") => {
            let error = state
                .audio_error
                .lock()
                .expect("remote audio error")
                .clone();
            respond(
                request,
                json_response(serde_json::json!({
                    "enabled": state.audio_enabled.load(Ordering::Relaxed),
                    "sequence": state.audio_sequence.load(Ordering::Acquire),
                    "error": error
                })),
            );
        }
        (Method::Post, "/audio") => {
            let value = read_json(&mut request).unwrap_or_else(|_| serde_json::json!({}));
            if let Some(enabled) = value.get("enabled").and_then(|value| value.as_bool()) {
                state.audio_enabled.store(enabled, Ordering::Relaxed);
                if enabled {
                    state.note_audio_request();
                    *state.audio_error.lock().expect("remote audio error") = None;
                }
                respond(
                    request,
                    json_response(serde_json::json!({"ok": true, "enabled": enabled})),
                );
            } else {
                respond(
                    request,
                    json_response(serde_json::json!({"fout": "Ongeldige audio-instelling."}))
                        .with_status_code(400),
                );
            }
        }
        (Method::Get, "/audio/chunks") => {
            state.note_audio_request();
            let since = request_url(&request, "since").parse::<u64>().unwrap_or(0);
            let chunks = state.audio_chunks.lock().expect("remote audio chunks");
            let items = chunks
                .iter()
                .filter(|(sequence, _)| *sequence > since)
                .take(40)
                .map(|(sequence, bytes)| {
                    serde_json::json!({
                        "sequence": sequence,
                        "data": base64::engine::general_purpose::STANDARD.encode(bytes)
                    })
                })
                .collect::<Vec<_>>();
            respond(
                request,
                json_response(serde_json::json!({
                    "chunks": items,
                    "sampleRate": 44100,
                    "channels": 2,
                    "latest": state.audio_sequence.load(Ordering::Acquire),
                    "enabled": state.audio_enabled.load(Ordering::Relaxed),
                    "error": state.audio_error.lock().expect("remote audio error").clone()
                })),
            );
        }
        (Method::Get, "/monitors") => {
            let monitors = Screen::all().unwrap_or_default();
            let selected = state.monitor.lock().expect("monitor").clone();
            let items = monitors
                .iter()
                .enumerate()
                .map(|(index, screen)| {
                    serde_json::json!({
                        "i": index,
                        "w": screen.display_info.width,
                        "h": screen.display_info.height,
                        "primary": screen.display_info.is_primary
                    })
                })
                .collect::<Vec<_>>();
            respond(
                request,
                json_response(serde_json::json!({"monitors": items, "active": selected})),
            );
        }
        (Method::Post, "/monitor") => {
            let value = read_json(&mut request).unwrap_or_else(|_| serde_json::json!({}));
            let count = Screen::all().map(|items| items.len()).unwrap_or(0);
            let mut selection = state.monitor.lock().expect("monitor");
            if let Some(i) = value["only"].as_u64().filter(|i| *i < count as u64) {
                *selection = Some(vec![i as usize]);
            } else if let Some(toggle) = value.get("toggle").and_then(|v| v.as_u64()) {
                toggle_monitor_selection(&mut selection, toggle as usize, count);
            } else if value.get("all").and_then(|v| v.as_bool()).unwrap_or(false) {
                *selection = None;
            }
            let active = selection.clone();
            drop(selection);
            respond(
                request,
                json_response(serde_json::json!({"ok": true, "active": active})),
            );
        }
        (Method::Post, "/input") => {
            if let Ok(value) = read_json(&mut request) {
                process_input(&value, state);
            }
            respond(request, Response::empty(204));
        }
        (Method::Get, "/fs/list") => {
            let path = request_url(&request, "pad");
            respond(request, list_response(path));
        }
        (Method::Get, "/fs/download") => {
            let path = PathBuf::from(request_url(&request, "pad"));
            match fs::File::open(&path) {
                Ok(file) => respond(
                    request,
                    Response::from_file(file).with_header(header(&format!(
                        "Content-Disposition: attachment; filename*=UTF-8''{}",
                        urlencoding::encode(
                            &path.file_name().unwrap_or_default().to_string_lossy()
                        )
                    ))),
                ),
                Err(_) => respond(request, Response::empty(404)),
            }
        }
        (Method::Post, "/fs/transfer") => {
            let reply = state.transfers.handle(&mut request).unwrap_or_else(|e| {
                json_response(serde_json::json!({"fout":e.to_string()})).with_status_code(400)
            });
            respond(request, reply);
        }
        (Method::Get, "/fs/desktop") => {
            respond(
                request,
                json_response(
                    serde_json::json!({"pad":directories::UserDirs::new().and_then(|u|u.desktop_dir().map(|p|p.display().to_string()))}),
                ),
            );
        }
        (Method::Get, "/fs/thumb") => {
            let result = (|| -> Result<Vec<u8>> {
                let mut reader = image::ImageReader::open(request_url(&request, "pad"))?;
                let mut limits = image::Limits::default();
                limits.max_alloc = Some(96 * 1024 * 1024);
                reader.limits(limits);
                let mut bytes = io::Cursor::new(Vec::new());
                reader
                    .decode()?
                    .thumbnail(72, 72)
                    .write_to(&mut bytes, ImageFormat::Png)?;
                Ok(bytes.into_inner())
            })();
            match result {
                Ok(data) => respond(
                    request,
                    Response::from_data(data).with_header(header("Content-Type: image/png")),
                ),
                Err(_) => respond(request, Response::empty(404)),
            }
        }
        (Method::Post, "/fs/action") => {
            let result = read_json(&mut request)
                .map_err(anyhow::Error::from)
                .and_then(file_action);
            respond(
                request,
                json_response(match result {
                    Ok(()) => serde_json::json!({"ok": true}),
                    Err(error) => serde_json::json!({"fout": error.to_string()}),
                }),
            );
        }
        (Method::Get, "/clipboard-seq") => respond(
            request,
            json_response(serde_json::json!({"seq": clipboard_sequence()}))
                .with_header(header("Cache-Control: no-store")),
        ),
        (Method::Get, "/clipboard-get") => respond(request, clipboard_get()),
        (Method::Post, "/clipboard-set") => {
            let result = read_json(&mut request)
                .map_err(anyhow::Error::from)
                .and_then(clipboard_set);
            respond(
                request,
                json_response(match result {
                    Ok(()) => serde_json::json!({"ok": true, "seq": clipboard_sequence()}),
                    Err(error) => serde_json::json!({"fout": error.to_string()}),
                }),
            );
        }
        (Method::Get, "/config") => {
            let view = state.view.lock().expect("view");
            let resolutions = list_resolutions()
                .into_iter()
                .map(|(width, height)| serde_json::json!({"w": width, "h": height}))
                .collect::<Vec<_>>();
            let (width, height) = current_resolution().unwrap_or((view.width, view.height));
            respond(
                request,
                json_response(serde_json::json!({
                    "res": {"w": width, "h": height},
                    "resoluties": resolutions
                })),
            );
        }
        (Method::Post, "/resolution") => {
            let value = read_json(&mut request).unwrap_or_else(|_| serde_json::json!({}));
            let wanted = (
                value.get("w").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
                value.get("h").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
            );
            let selected = best_resolution(list_resolutions(), wanted.0, wanted.1);
            if let (Some(selected), Some(current)) = (selected, current_resolution()) {
                let ok = change_resolution(state, current, selected);
                respond(
                    request,
                    json_response(if ok {
                        serde_json::json!({"ok": true, "w": selected.0, "h": selected.1})
                    } else {
                        serde_json::json!({"fout": "Deze resolutie kon niet worden ingesteld."})
                    }),
                );
            } else {
                respond(
                    request,
                    json_response(
                        serde_json::json!({"fout": "Ongeldige of niet-ondersteunde resolutie."}),
                    ),
                );
            }
        }
        _ => respond(request, Response::empty(404)),
    }
}

fn reserve_request_slot(active_requests: &AtomicUsize) -> bool {
    let mut active = active_requests.load(Ordering::Relaxed);
    loop {
        if active >= 32 {
            return false;
        }
        match active_requests.compare_exchange_weak(
            active,
            active + 1,
            Ordering::AcqRel,
            Ordering::Relaxed,
        ) {
            Ok(_) => return true,
            Err(current) => active = current,
        }
    }
}

fn capture_loop(state: Arc<RemoteState>, log: Logger) {
    let mut encoder = None;
    let mut index = 0;
    let mut cleanup = Instant::now();
    while !state.stop.load(Ordering::Relaxed) {
        let start = Instant::now();
        if cleanup.elapsed() >= Duration::from_secs(60) {
            state.transfers.clean();
            cleanup = Instant::now();
        }
        let rtc = state.video.active();
        let jpeg = state.video.needs_jpeg();
        if !rtc {
            encoder = None;
            *state.video.encoder.lock().unwrap() = "";
            if !jpeg {
                thread::sleep(Duration::from_millis(40));
                continue;
            }
        }
        let result = (|| -> Result<()> {
            let screens = Screen::all()?;
            let selected = state.monitor.lock().expect("monitor").clone();
            let chosen: Vec<_> = if let Some(indices) = selected {
                indices
                    .into_iter()
                    .filter_map(|index| screens.get(index).copied())
                    .collect()
            } else {
                screens
            };
            if chosen.is_empty() {
                return Ok(());
            }
            let mut x = 0;
            let mut width = 0;
            let mut height = 0;
            let mut captured = Vec::new();
            for screen in chosen {
                let image = screen.capture()?;
                let image = RgbaImage::from_raw(image.width(), image.height(), image.into_raw())
                    .context("schermafbeelding converteren")?;
                width += image.width();
                height = height.max(image.height());
                captured.push((screen, image));
            }
            let mut composed = if captured.len() == 1 {
                None
            } else {
                Some(RgbaImage::new(width, height))
            };
            let mut segments = Vec::new();
            for (screen, image) in captured {
                segments.push(Segment {
                    x,
                    width: image.width(),
                    height: image.height(),
                    absolute_x: screen.display_info.x,
                    absolute_y: screen.display_info.y,
                });
                x += image.width();
                if let Some(target) = composed.as_mut() {
                    image::imageops::replace(target, &image, (x - image.width()) as i64, 0)
                } else {
                    composed = Some(image)
                }
            }
            let composed = composed.unwrap();
            let width_limit = 1920 * segments.len().min(3) as u32;
            let resized = if width > width_limit {
                let new_height = (height as f32 * width_limit as f32 / width as f32) as u32;
                DynamicImage::ImageRgba8(composed).resize(
                    width_limit,
                    new_height,
                    image::imageops::FilterType::Triangle,
                )
            } else {
                DynamicImage::ImageRgba8(composed)
            };
            if rtc
                && let Err(error) = video::Encoder::feed(&mut encoder, &mut index, &state, &resized)
            {
                log.log(format!("WebRTC encoder: {error}"), LogLevel::Warning);
            }
            if jpeg {
                let mut bytes = Vec::new();
                JpegEncoder::new_with_quality(
                    &mut bytes,
                    state.jpeg_quality.load(Ordering::Relaxed) as u8,
                )
                .encode_image(&resized.to_rgb8())?;
                state
                    .video
                    .bytes
                    .fetch_add(bytes.len() as u64, Ordering::Relaxed);
                *state.frame.lock().expect("remote frame") = bytes;
            }
            *state.view.lock().expect("remote view") = View {
                segments,
                width,
                height,
            };
            state.frame_sequence.fetch_add(1, Ordering::Release);
            Ok(())
        })();
        if let Err(error) = result {
            log.log(format!("Schermcapture-fout: {error}"), LogLevel::Warning);
            thread::sleep(Duration::from_secs(1));
        }
        thread::sleep(Duration::from_millis(33).saturating_sub(start.elapsed()));
    }
}

fn audio_capture_loop(state: Arc<RemoteState>, log: Logger) {
    while !state.stop.load(Ordering::Relaxed) {
        if !state.audio_enabled.load(Ordering::Relaxed) {
            state
                .audio_chunks
                .lock()
                .expect("remote audio chunks")
                .clear();
            thread::sleep(Duration::from_millis(150));
            continue;
        }
        if let Err(error) = capture_system_audio(&state) {
            if state.audio_enabled.swap(false, Ordering::Relaxed) {
                let message = format!("Pc-audio kon niet worden gestart: {error}");
                *state.audio_error.lock().expect("remote audio error") = Some(message.clone());
                log.log(message, LogLevel::Warning);
            }
        }
    }
}

fn capture_system_audio(state: &RemoteState) -> Result<()> {
    windows_core::init_mta().context("WASAPI COM initialiseren")?;
    let mut client = wasapi::AudioClient::new_default_device_client(wasapi::Direction::Render)
        .join()
        .map_err(|error| anyhow::anyhow!("standaard audio-uitvoer openen: {error}"))?;
    let format = wasapi::WaveFormat::new(32, 32, wasapi::SampleType::Float, 44_100, 2, None);
    client
        .initialize_client(
            &format,
            wasapi::Direction::Capture,
            wasapi::StreamMode::EventsShared {
                autoconvert: true,
                buffer_duration_hns: 0,
            },
            None,
        )
        .map_err(|error| anyhow::anyhow!("WASAPI-loopback initialiseren: {error}"))?;
    let event = client
        .set_get_eventhandle()
        .map_err(|error| anyhow::anyhow!("WASAPI-audio-event instellen: {error}"))?;
    let capture = client
        .get_audiocaptureclient()
        .map_err(|error| anyhow::anyhow!("WASAPI-capture openen: {error}"))?;
    client
        .start_stream()
        .map_err(|error| anyhow::anyhow!("WASAPI-capture starten: {error}"))?;
    while !state.stop.load(Ordering::Relaxed) && state.audio_enabled.load(Ordering::Relaxed) {
        if !state.audio_client_recently_active() {
            state.audio_enabled.store(false, Ordering::Relaxed);
            break;
        }
        match event.wait_for_event(100) {
            Ok(()) => {}
            Err(wasapi::WasapiError::EventTimeout) => continue,
            Err(error) => {
                anyhow::bail!("Wachten op WASAPI-audio mislukt: {error}");
            }
        }
        let mut bytes = VecDeque::new();
        capture
            .read_from_device_to_deque(&mut bytes)
            .map_err(|error| anyhow::anyhow!("WASAPI-audiopakket lezen mislukt: {error}"))?;
        if !bytes.is_empty() {
            publish_audio_chunk(state, bytes.into_iter().collect());
        }
    }
    client
        .stop_stream()
        .map_err(|error| anyhow::anyhow!("WASAPI-capture stoppen mislukt: {error}"))?;
    Ok(())
}

fn publish_audio_chunk(state: &RemoteState, bytes: Vec<u8>) {
    let sequence = state.audio_sequence.fetch_add(1, Ordering::AcqRel) + 1;
    let mut chunks = state.audio_chunks.lock().expect("remote audio chunks");
    chunks.push_back((sequence, bytes));
    while chunks.len() > 200 {
        chunks.pop_front();
    }
}

struct FrameStream {
    token: String,
    state: Arc<RemoteState>,
    last_sequence: u64,
    pending: Vec<u8>,
    offset: usize,
}

impl FrameStream {
    fn new(state: Arc<RemoteState>, token: String) -> Self {
        Self {
            token,
            state,
            last_sequence: 0,
            pending: Vec::new(),
            offset: 0,
        }
    }
}

impl Read for FrameStream {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        if self.offset >= self.pending.len() {
            self.pending.clear();
            self.offset = 0;
            loop {
                self.state.video.request_jpeg();
                if self.state.stop.load(Ordering::Relaxed)
                    || !self
                        .state
                        .sessions
                        .lock()
                        .unwrap()
                        .get(&self.token)
                        .is_some_and(|s| s.expires > Instant::now())
                {
                    return Ok(0);
                }
                let sequence = self.state.frame_sequence.load(Ordering::Acquire);
                if sequence > self.last_sequence {
                    let frame = self.state.frame.lock().expect("remote frame").clone();
                    self.last_sequence = sequence;
                    if !frame.is_empty() {
                        self.pending.extend_from_slice(
                            format!(
                                "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                                frame.len()
                            )
                            .as_bytes(),
                        );
                        self.pending.extend_from_slice(&frame);
                        self.pending.extend_from_slice(b"\r\n");
                        break;
                    }
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        let count = output.len().min(self.pending.len() - self.offset);
        output[..count].copy_from_slice(&self.pending[self.offset..self.offset + count]);
        self.offset += count;
        Ok(count)
    }
}

fn process_input(data: &serde_json::Value, state: &RemoteState) {
    let event = data.get("t").and_then(|v| v.as_str()).unwrap_or("");
    match event {
        "move" | "down" | "up" => {
            let x = data
                .get("x")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let y = data
                .get("y")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                .clamp(0.0, 1.0);
            let view = state.view.lock().expect("view");
            let virtual_x = x * view.width as f64;
            let virtual_y = y * view.height as f64;
            let segment = view
                .segments
                .iter()
                .find(|segment| virtual_x < (segment.x + segment.width) as f64)
                .or_else(|| view.segments.last());
            if let Some(segment) = segment {
                let px = segment.absolute_x
                    + ((virtual_x - segment.x as f64).clamp(0.0, segment.width as f64 - 1.0))
                        as i32;
                let py =
                    segment.absolute_y + virtual_y.clamp(0.0, segment.height as f64 - 1.0) as i32;
                unsafe {
                    SetCursorPos(px, py);
                    if event != "move" {
                        let button = data.get("b").and_then(|v| v.as_i64()).unwrap_or(0);
                        let (down, up) = match button {
                            1 => (0x0020, 0x0040),
                            2 => (0x0008, 0x0010),
                            _ => (0x0002, 0x0004),
                        };
                        mouse_event(if event == "down" { down } else { up }, 0, 0, 0, 0);
                    }
                }
            }
        }
        "wheel" => unsafe {
            mouse_event(
                0x0800,
                0,
                0,
                data.get("d").and_then(|v| v.as_i64()).unwrap_or(0) as u32,
                0,
            );
        },
        "key" => {
            let code = data.get("code").and_then(|v| v.as_str()).unwrap_or("");
            let key = data.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let down = data.get("down").and_then(|v| v.as_bool()).unwrap_or(false);
            send_key(code, key, down);
        }
        _ => {}
    }
}

fn send_key(code: &str, key: &str, down: bool) {
    let vk = match code {
        "Enter" => 0x0d,
        "Backspace" => 0x08,
        "Tab" => 0x09,
        "Escape" => 0x1b,
        "Delete" => 0x2e,
        "Insert" => 0x2d,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "ArrowLeft" => 0x25,
        "ArrowUp" => 0x26,
        "ArrowRight" => 0x27,
        "ArrowDown" => 0x28,
        "ShiftLeft" => 0xa0,
        "ShiftRight" => 0xa1,
        "ControlLeft" => 0xa2,
        "ControlRight" => 0xa3,
        "AltLeft" => 0xa4,
        "AltRight" => 0xa5,
        "MetaLeft" => 0x5b,
        "MetaRight" => 0x5c,
        "Space" => 0x20,
        _ if code.starts_with('F') => code[1..]
            .parse::<u8>()
            .ok()
            .filter(|value| (1..=12).contains(value))
            .map(|value| 0x6f + value)
            .unwrap_or(0),
        _ => 0,
    };
    let (vk, modifiers) = if vk != 0 {
        (vk, 0)
    } else if let Some(character) = key.encode_utf16().next() {
        let scan = unsafe { VkKeyScanW(character) };
        if scan == -1 {
            return;
        }
        (scan as u8, scan >> 8)
    } else {
        return;
    };
    // Without this flag Windows treats arrows and friends as numpad keys, which breaks Shift-selection.
    let extended = u32::from(matches!(
        vk,
        0x21..=0x28 | 0x2d | 0x2e | 0x5b | 0x5c | 0xa3 | 0xa5
    ));
    unsafe {
        if !down {
            keybd_event(vk, 0, extended | 2, 0);
            return;
        }
        // Shift/Ctrl/Alt needed for the character are pressed only briefly, so
        // that a modifier the user is physically holding is never released.
        let temporary = [(1, 0x10_u8), (2, 0x11), (4, 0x12)]
            .into_iter()
            .filter(|(bit, key)| modifiers & bit != 0 && GetAsyncKeyState(i32::from(*key)) >= 0)
            .map(|(_, key)| key)
            .collect::<Vec<_>>();
        for key in &temporary {
            keybd_event(*key, 0, 0, 0);
        }
        keybd_event(vk, 0, extended, 0);
        for key in temporary.iter().rev() {
            keybd_event(*key, 0, 2, 0);
        }
    }
}

fn clipboard_sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

fn list_response(path: String) -> Response<std::io::Cursor<Vec<u8>>> {
    if path.is_empty() {
        let drives = (b'A'..=b'Z')
            .filter(|letter| Path::new(&format!("{}:\\", *letter as char)).exists())
            .map(|letter| {
                serde_json::json!({"naam": format!("{}:\\", letter as char), "dir": true, "grootte": 0, "gewijzigd": ""})
            })
            .collect::<Vec<_>>();
        return json_response(serde_json::json!({"pad": "", "parent": null, "items": drives}));
    }
    match fs::read_dir(&path) {
        Ok(entries) => {
            let parent = Path::new(&path)
                .parent()
                .map(|value| value.display().to_string())
                .unwrap_or_default();
            let mut items = entries
                .flatten()
                .filter_map(|entry| {
                    let metadata = entry.metadata().ok()?;
                    Some(serde_json::json!({
                        "naam": entry.file_name().to_string_lossy(),
                        "dir": metadata.is_dir(),
                        "grootte": if metadata.is_dir() { 0 } else { metadata.len() },
                        "gewijzigd": metadata.modified().ok().map(|time| {
                            let date: chrono::DateTime<chrono::Local> = time.into();
                            date.format("%d-%m-%Y %H:%M").to_string()
                        }).unwrap_or_default()
                    }))
                })
                .collect::<Vec<_>>();
            items.sort_by(|a, b| {
                let a_dir = a["dir"].as_bool().unwrap_or(false);
                let b_dir = b["dir"].as_bool().unwrap_or(false);
                b_dir.cmp(&a_dir).then_with(|| {
                    a["naam"]
                        .as_str()
                        .unwrap_or("")
                        .cmp(b["naam"].as_str().unwrap_or(""))
                })
            });
            json_response(serde_json::json!({"pad": path, "parent": parent, "items": items}))
        }
        Err(error) => json_response(serde_json::json!({"fout": error.to_string()})),
    }
}

fn file_action(value: serde_json::Value) -> Result<()> {
    let action = value.get("actie").and_then(|v| v.as_str()).unwrap_or("");
    let path = PathBuf::from(value.get("pad").and_then(|v| v.as_str()).unwrap_or(""));
    let name = value.get("naam").and_then(|v| v.as_str()).unwrap_or("");
    match action {
        "mkdir" => {
            fs::create_dir_all(path.join(if name.is_empty() { "Nieuwe map" } else { name }))?
        }
        "delete" if path.is_dir() => fs::remove_dir_all(path)?,
        "delete" => fs::remove_file(path)?,
        "rename" => {
            fs::rename(&path, path.parent().unwrap_or(Path::new(".")).join(name))?;
        }
        "copy" => {
            let destination = PathBuf::from(value["doel"].as_str().unwrap_or(""));
            fs::copy(path, destination)?;
        }
        "move" => {
            let destination = PathBuf::from(value["doel"].as_str().unwrap_or(""));
            fs::rename(path, destination)?;
        }
        _ => anyhow::bail!("onbekende actie"),
    }
    Ok(())
}

fn clipboard_get() -> Response<std::io::Cursor<Vec<u8>>> {
    let mut clipboard = match arboard::Clipboard::new() {
        Ok(clipboard) => clipboard,
        Err(error) => {
            return json_response(serde_json::json!({"type": "leeg", "fout": error.to_string()}));
        }
    };
    if let Ok(text) = clipboard.get_text()
        && !text.is_empty()
    {
        return json_response(serde_json::json!({"type": "text", "data": text}));
    }
    if let Ok(image) = clipboard.get_image()
        && let Some(image) = image::RgbaImage::from_raw(
            image.width as u32,
            image.height as u32,
            image.bytes.into_owned(),
        )
    {
        let mut bytes = Vec::new();
        if image
            .write_to(&mut std::io::Cursor::new(&mut bytes), ImageFormat::Png)
            .is_ok()
        {
            return json_response(serde_json::json!({
                "type": "image",
                "data": base64::engine::general_purpose::STANDARD.encode(bytes)
            }));
        }
    }
    json_response(serde_json::json!({"type": "leeg", "data": ""}))
}

fn clipboard_set(value: serde_json::Value) -> Result<()> {
    let mut clipboard = arboard::Clipboard::new()?;
    match value.get("type").and_then(|v| v.as_str()).unwrap_or("") {
        "text" => clipboard.set_text(value.get("data").and_then(|v| v.as_str()).unwrap_or(""))?,
        "image" => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(value.get("data").and_then(|v| v.as_str()).unwrap_or(""))?;
            let image = image::load_from_memory(&bytes)?.to_rgba8();
            clipboard.set_image(arboard::ImageData {
                width: image.width() as usize,
                height: image.height() as usize,
                bytes: Cow::Owned(image.into_raw()),
            })?;
        }
        _ => anyhow::bail!("onbekend klembordtype"),
    }
    Ok(())
}

fn firewall(add: bool) {
    if add {
        run_quiet(
            "netsh",
            &[
                "advfirewall",
                "firewall",
                "add",
                "rule",
                "name=CdR Toolkit Remote",
                "dir=in",
                "action=allow",
                "protocol=TCP",
                &format!("localport={PORT}"),
            ],
        );
    } else {
        for name in ["CdR Toolkit Remote", "CharlesOnderhoud Remote"] {
            run_quiet(
                "netsh",
                &[
                    "advfirewall",
                    "firewall",
                    "delete",
                    "rule",
                    &format!("name={name}"),
                ],
            );
        }
    }
}

fn random_token() -> String {
    use std::fmt::Write;
    let mut bytes = [0; 16];
    rand::rng().fill(&mut bytes);
    let mut token = String::new();
    for byte in bytes {
        write!(&mut token, "{byte:02x}").expect("token");
    }
    token
}

fn read_json(request: &mut Request) -> serde_json::Result<serde_json::Value> {
    let mut body = String::new();
    request.as_reader().read_to_string(&mut body).ok();
    serde_json::from_str(&body)
}

fn request_url(request: &Request, key: &str) -> String {
    Url::parse(&format!("http://localhost{}", request.url()))
        .ok()
        .and_then(|url| {
            url.query_pairs()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.into_owned())
        })
        .unwrap_or_default()
}

fn login_response(error: bool, status: u16) -> Response<std::io::Cursor<Vec<u8>>> {
    let message = if error {
        "<p style='color:#f66'>Inloggen mislukt. Controleer je gegevens en authenticatorcode.</p>"
    } else {
        ""
    };
    Response::from_string(format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1,viewport-fit=cover'><link rel=manifest href=/manifest.webmanifest><link rel=apple-touch-icon href=/icon.png><meta name=color-scheme content=dark><style>*{{box-sizing:border-box}}body{{background:#111;color:#ddd;font:16px system-ui;display:flex;min-height:100vh;align-items:center;justify-content:center;margin:0;padding:20px}}form{{background:#1e1e1e;padding:24px;border-radius:12px;width:min(100%,360px);text-align:center}}input,button{{display:block;width:100%;padding:13px;font-size:16px;margin:10px 0;border-radius:7px}}input{{background:#101216;color:#fff;border:1px solid #454b55}}button{{background:#3c5ddd;color:white;border:0;font-weight:600}}button:disabled{{opacity:.6}}#loginError{{color:#f66}}</style><form method=post action=/login><h3>CdR Toolkit</h3><input name=user autocomplete=username autofocus placeholder=Gebruikersnaam required><input type=password name=pw autocomplete=current-password placeholder=Wachtwoord required><input name=otp inputmode=numeric autocomplete=one-time-code pattern='[0-9]{{6}}' maxlength=6 placeholder='Authenticatorcode' required><button>Inloggen</button><p id=loginError role=alert aria-live=polite>{message}</p></form><script>const form=document.querySelector('form'),error=document.getElementById('loginError'),submit=form.querySelector('button');form.addEventListener('submit',async event=>{{event.preventDefault();submit.disabled=true;error.textContent='';try{{const response=await fetch('/login',{{method:'POST',headers:{{'Accept':'application/json','Content-Type':'application/x-www-form-urlencoded'}},body:new URLSearchParams(new FormData(form)),credentials:'same-origin'}});const result=await response.json();if(!response.ok){{error.textContent=result.error||'Inloggen mislukt. Controleer je gegevens en authenticatorcode.';submit.disabled=false;return}}window.location.replace('/')}}catch(_error){{error.textContent='De server is niet bereikbaar. Controleer de verbinding en probeer opnieuw.';submit.disabled=false}}}});</script>"
    ))
    .with_status_code(status)
    .with_header(header("Content-Type: text/html; charset=utf-8"))
}

fn login_error_response(accepts_json: bool, status: u16) -> Response<std::io::Cursor<Vec<u8>>> {
    if accepts_json {
        json_response(serde_json::json!({
            "error": "Inloggen mislukt. Controleer je gegevens en authenticatorcode."
        }))
        .with_status_code(status)
    } else {
        login_response(true, status)
    }
}

fn login_success_response(accepts_json: bool, token: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let response = if accepts_json {
        json_response(serde_json::json!({"ok": true}))
    } else {
        string_html_response(
            "<!doctype html><meta charset=utf-8><meta name=viewport content='width=device-width,initial-scale=1'><meta http-equiv=refresh content='0;url=/'><title>Ingelogd</title><p>Inloggen gelukt. <a href='/'>Ga verder</a>.</p>".to_owned(),
        )
    };
    response.with_header(header(&format!(
        "Set-Cookie: token={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age=28800"
    )))
}

fn string_html_response(html: String) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(html).with_header(header("Content-Type: text/html; charset=utf-8"))
}

fn json_response(value: serde_json::Value) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(value.to_string()).with_header(header("Content-Type: application/json"))
}

fn header(raw: &str) -> Header {
    let (name, value) = raw.split_once(':').expect("header separator");
    Header::from_bytes(name.trim().as_bytes(), value.trim().as_bytes()).expect("header")
}

fn respond<R: Read + Send + 'static>(request: Request, response: Response<R>) {
    let response = response
        .with_header(header("X-Content-Type-Options: nosniff"))
        .with_header(header("X-Frame-Options: DENY"))
        .with_header(header("Referrer-Policy: no-referrer"))
        .with_header(header(
            "Content-Security-Policy: default-src 'self'; img-src 'self' data: blob:; frame-src blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; connect-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'",
        ))
        .with_header(header("Cache-Control: no-store"));
    let _ = request.respond(response);
}

fn same_origin(request: &Request) -> bool {
    let origin = request
        .headers()
        .iter()
        .find(|header| header.field.equiv("Origin"))
        .map(|header| header.value.as_str());
    let Some(origin) = origin else {
        return true;
    };
    let host = request
        .headers()
        .iter()
        .find(|header| header.field.equiv("Host"))
        .map(|header| header.value.as_str());
    host.is_some_and(|host| origin.trim_end_matches('/') == format!("http://{host}"))
}

fn cookie_token(request: &Request) -> Option<&str> {
    request
        .headers()
        .iter()
        .find(|header| header.field.equiv("Cookie"))
        .map(|header| header.value.as_str())
        .into_iter()
        .flat_map(|cookies| cookies.split(';'))
        .filter_map(|cookie| cookie.trim().strip_prefix("token="))
        .find(|value| !value.is_empty())
}

fn is_safari_browser(user_agent: &str) -> bool {
    user_agent.contains("Safari")
        && !["Chrome", "Chromium", "CriOS", "FxiOS", "Edg"]
            .iter()
            .any(|browser| user_agent.contains(browser))
}

#[cfg(test)]
mod remote_browser_tests {
    use std::io::Read;
    use std::sync::atomic::AtomicUsize;

    use super::{
        is_safari_browser, login_error_response, login_response, login_success_response,
        remote_page, reserve_request_slot,
    };

    #[test]
    fn detects_mobile_safari_without_misclassifying_chrome() {
        assert!(is_safari_browser(
            "Mozilla/5.0 (iPad; CPU OS 17_0 like Mac OS X) AppleWebKit/605.1.15 Version/17.0 Mobile/15E148 Safari/604.1"
        ));
        assert!(!is_safari_browser(
            "Mozilla/5.0 (iPad; CPU OS 17_0 like Mac OS X) AppleWebKit/605.1.15 CriOS/120.0 Mobile/15E148 Safari/604.1"
        ));
    }

    #[test]
    fn page_selects_safari_fallback_or_pushed_stream_and_has_touch_tools() {
        let safari = remote_page(true, super::Role::Admin);
        assert!(safari.contains("const safariMode=true;"));
        assert!(safari.contains("/screen.jpg?t="));
        assert!(safari.contains("safariTouchBar"));
        assert!(safari.contains("touch-pointer"));
        assert!(safari.contains("scrollRemainder"));
        assert!(safari.contains("Rechtsklik"));
        assert!(safari.contains("object-fit: contain"));
        assert!(safari.contains("wireTouchDrag"));
        assert!(safari.contains("touch-drag-preview"));
        assert!(safari.contains("Touchpad"));
        assert!(safari.contains("RTCPeerConnection"));
        assert!(safari.contains("getStats()"));
        assert!(safari.contains("X-CRC"));
        assert!(safari.contains("id=quality"));
        assert!(safari.contains("id=audioToggle"));

        let modern = remote_page(false, super::Role::Admin);
        assert!(modern.contains("const safariMode=false;"));
        assert!(modern.contains("/stream.mjpg"));
        assert!(!modern.contains("setInterval(()=>img.src='/screen.jpg?t='+Date.now(),100)"));
    }

    #[test]
    fn login_success_sets_session_cookie_without_download_or_post_redirect() {
        for (accepts_json, expected_type) in [
            (true, "application/json"),
            (false, "text/html; charset=utf-8"),
        ] {
            let response = login_success_response(accepts_json, "test-session");
            assert_eq!(response.status_code().0, 200);
            assert!(response.headers().iter().any(|header| {
                header.field.equiv("Content-Type") && header.value.as_str() == expected_type
            }));
            assert!(response.headers().iter().any(|header| {
                header.field.equiv("Set-Cookie")
                    && header.value.as_str().contains("token=test-session")
            }));
            assert!(
                !response
                    .headers()
                    .iter()
                    .any(|header| header.field.equiv("Content-Disposition"))
            );
            assert!(
                !response
                    .headers()
                    .iter()
                    .any(|header| header.field.equiv("Location"))
            );

            let mut body = String::new();
            response.into_reader().read_to_string(&mut body).unwrap();
            if accepts_json {
                assert_eq!(body, r#"{"ok":true}"#);
            } else {
                assert!(body.contains("http-equiv=refresh"));
            }
        }
    }

    #[test]
    fn login_page_handles_form_submission_without_top_level_post() {
        let mut body = String::new();
        login_response(false, 200)
            .into_reader()
            .read_to_string(&mut body)
            .unwrap();
        assert!(body.contains("fetch('/login'"));
        assert!(body.contains("window.location.replace('/')"));
        assert_eq!(login_error_response(true, 401).status_code().0, 401);
    }

    #[test]
    fn request_worker_slots_are_bounded() {
        let active = AtomicUsize::new(0);
        for _ in 0..32 {
            assert!(reserve_request_slot(&active));
        }
        assert!(!reserve_request_slot(&active));
    }
}

fn remote_page(safari: bool, role: Role) -> String {
    let scripts = concat!(
        include_str!("remote/base.js"),
        "\n",
        include_str!("remote/input.js"),
        "\n",
        include_str!("remote/files.js"),
        "\n",
        include_str!("remote/transfers.js"),
        "\n",
        include_str!("remote/audio.js"),
        "\n",
        include_str!("remote/ui.js"),
        "\n",
        include_str!("remote/video.js"),
        "\n",
        include_str!("remote/manage.js")
    );
    include_str!("remote/index.html")
        .replace("/*STYLE*/", include_str!("remote/style.css"))
        .replace(
            "/*CODE*/",
            &format!("const safariMode={safari};const role='{role:?}';\n{scripts}"),
        )
}

#[repr(C)]
#[derive(Default)]
struct DevMode {
    device_name: [u16; 32],
    spec_version: u16,
    driver_version: u16,
    size: u16,
    driver_extra: u16,
    fields: u32,
    orientation: i16,
    paper_size: i16,
    paper_length: i16,
    paper_width: i16,
    scale: i16,
    copies: i16,
    default_source: i16,
    print_quality: i16,
    color: i16,
    duplex: i16,
    y_resolution: i16,
    tt_option: i16,
    collate: i16,
    form_name: [u16; 32],
    log_pixels: u16,
    bits_per_pixel: u32,
    width: u32,
    height: u32,
    display_flags: u32,
    display_frequency: u32,
    icm_method: u32,
    icm_intent: u32,
    media_type: u32,
    dither_type: u32,
    reserved1: u32,
    reserved2: u32,
    panning_width: u32,
    panning_height: u32,
}

fn current_resolution() -> Option<(u32, u32)> {
    let mut mode = DevMode {
        size: std::mem::size_of::<DevMode>() as u16,
        ..Default::default()
    };
    (unsafe { EnumDisplaySettingsW(std::ptr::null(), u32::MAX, &mut mode) } != 0)
        .then_some((mode.width, mode.height))
        .filter(|(width, height)| *width >= 320 && *height >= 240)
}

fn list_resolutions() -> Vec<(u32, u32)> {
    let mut result = Vec::new();
    let mut index = 0;
    loop {
        let mut mode = DevMode {
            size: std::mem::size_of::<DevMode>() as u16,
            ..Default::default()
        };
        if unsafe { EnumDisplaySettingsW(std::ptr::null(), index, &mut mode) } == 0 {
            break;
        }
        let resolution = (mode.width, mode.height);
        if mode.bits_per_pixel == 32 && mode.width >= 800 && !result.contains(&resolution) {
            result.push(resolution);
        }
        index += 1;
    }
    result.sort_by_key(|(width, height)| std::cmp::Reverse(width * height));
    result
}

fn best_resolution(modes: Vec<(u32, u32)>, width: u32, height: u32) -> Option<(u32, u32)> {
    modes.into_iter().min_by_key(|(mode_width, mode_height)| {
        (
            ((*mode_width as i64) * height as i64 - (*mode_height as i64) * width as i64).abs(),
            mode_width.abs_diff(width) + mode_height.abs_diff(height),
        )
    })
}

fn change_resolution(state: &RemoteState, current: (u32, u32), target: (u32, u32)) -> bool {
    let mut original = state.original_resolution.lock().expect("resolution");
    if original.is_none() {
        *original = Some(current);
    }
    target == current || set_resolution(target)
}

fn apply_default_resolution(state: &RemoteState) {
    let target = best_resolution(list_resolutions(), 1920, 1080);
    let (Some(target), Some(current)) = (target, current_resolution()) else {
        state.log.log(
            "Full HD kon niet worden bepaald; de huidige schermresolutie blijft actief.",
            LogLevel::Warning,
        );
        return;
    };
    if target == current {
        return;
    }
    if change_resolution(state, current, target) {
        state.log.log(
            format!(
                "Schermresolutie tijdelijk op {}x{} gezet (bij stoppen hersteld).",
                target.0, target.1
            ),
            LogLevel::Info,
        );
    } else {
        state.log.log(
            "Full HD kon niet worden ingesteld; de huidige schermresolutie blijft actief.",
            LogLevel::Warning,
        );
    }
}

fn set_resolution(resolution: (u32, u32)) -> bool {
    let mut mode = DevMode {
        size: std::mem::size_of::<DevMode>() as u16,
        ..Default::default()
    };
    if unsafe { EnumDisplaySettingsW(std::ptr::null(), u32::MAX, &mut mode) } == 0 {
        return false;
    }

    mode.width = resolution.0;
    mode.height = resolution.1;
    mode.fields = 0x0018_0000;
    unsafe { ChangeDisplaySettingsW(&mut mode, 0) == 0 }
}

#[cfg(test)]
mod resolution_tests {
    use super::best_resolution;

    #[test]
    fn selects_exact_full_hd() {
        assert_eq!(
            best_resolution(vec![(3840, 2160), (1920, 1080), (1280, 720)], 1920, 1080),
            Some((1920, 1080))
        );
    }

    #[test]
    fn selects_nearest_mode_if_full_hd_is_unavailable() {
        assert_eq!(
            best_resolution(vec![(1600, 900), (1366, 768)], 1920, 1080),
            Some((1600, 900))
        );
    }
}

unsafe extern "system" {
    #[link_name = "SetCursorPos"]
    fn SetCursorPos(x: i32, y: i32) -> i32;
    #[link_name = "mouse_event"]
    fn mouse_event(flags: u32, dx: u32, dy: u32, data: u32, extra: usize);
    #[link_name = "keybd_event"]
    fn keybd_event(key: u8, scan: u8, flags: u32, extra: usize);
    #[link_name = "VkKeyScanW"]
    fn VkKeyScanW(character: u16) -> i16;
    #[link_name = "GetAsyncKeyState"]
    fn GetAsyncKeyState(key: i32) -> i16;
    #[link_name = "GetClipboardSequenceNumber"]
    fn GetClipboardSequenceNumber() -> u32;
    #[link_name = "EnumDisplaySettingsW"]
    fn EnumDisplaySettingsW(device: *const u16, mode: u32, devmode: *mut DevMode) -> i32;
    #[link_name = "ChangeDisplaySettingsW"]
    fn ChangeDisplaySettingsW(devmode: *mut DevMode, flags: u32) -> i32;
}

#[link(name = "User32")]
unsafe extern "system" {}
