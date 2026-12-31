use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tiny_http::{Header, Response, Server};

use crate::config::{self, data_dir};
use crate::crypto;
use crate::ffmpeg;
use crate::logger::{LogLevel, Logger};
use crate::process::hidden_command;
use crate::{nest, onvif};

pub const WEB_PORT: u16 = 8777;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Camera {
    #[serde(default)]
    pub naam: String,
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_type")]
    #[serde(rename = "type")]
    pub camera_type: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default = "default_enabled")]
    pub aan: bool,
    #[serde(default)]
    pub ip: String,
    #[serde(default = "default_port")]
    pub poort: u16,
    #[serde(default)]
    pub gebruiker: String,
    #[serde(default)]
    pub wachtwoord: String,
}

fn default_type() -> String {
    "rtsp".into()
}

fn default_enabled() -> bool {
    true
}

fn default_port() -> u16 {
    80
}

impl Camera {
    pub fn display(&self) -> String {
        match self.camera_type.as_str() {
            "nest" => "Google Nest (cloud-stream)".into(),
            "onvif" => format!(
                "ONVIF — {}:{}{}",
                self.ip,
                self.poort,
                if self.url.is_empty() {
                    " (nog niet verbonden)"
                } else {
                    ""
                }
            ),
            _ => mask_url(&self.url),
        }
    }
}

/// Dashboard counters do not need decrypted camera credentials.
pub fn camera_counts() -> (usize, usize) {
    let Some(serde_json::Value::Array(items)) = config::get("eufy_cams") else {
        return (0, 0);
    };
    (
        items
            .iter()
            .filter(|item| item["aan"].as_bool().unwrap_or(true))
            .count(),
        items.len(),
    )
}

pub fn cameras() -> Vec<Camera> {
    config::get("eufy_cams")
        .and_then(|value| serde_json::from_value::<Vec<Camera>>(value).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|mut camera| {
            camera.url = crypto::decrypt(&camera.url);
            camera.gebruiker = crypto::decrypt(&camera.gebruiker);
            camera.wachtwoord = crypto::decrypt(&camera.wachtwoord);
            camera
        })
        .collect()
}

pub fn save_cameras(cameras: &[Camera]) -> Result<()> {
    let encrypted: Result<Vec<Camera>> = cameras
        .iter()
        .cloned()
        .map(|mut camera| {
            camera.url = crypto::encrypt(&camera.url)?;
            camera.gebruiker = crypto::encrypt(&camera.gebruiker)?;
            camera.wachtwoord = crypto::encrypt(&camera.wachtwoord)?;
            Ok(camera)
        })
        .collect();
    config::set("eufy_cams", serde_json::to_value(encrypted?)?)
}

pub fn mask_url(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let visible = rest.split_once('@').map(|(_, tail)| tail).unwrap_or(rest);
    format!("rtsp://{visible}")
}

pub fn raster_choice() -> String {
    config::get_string("cam_raster").unwrap_or_else(|| "auto".into())
}

pub fn set_raster(choice: &str, rows: u32, columns: u32) -> Result<()> {
    config::set("cam_raster", serde_json::json!(choice))?;
    config::set("cam_raster_rijen", serde_json::json!(rows.clamp(1, 8)))?;
    config::set(
        "cam_raster_kolommen",
        serde_json::json!(columns.clamp(1, 8)),
    )
}

pub const RASTER_TEMPLATES: [(&str, &str); 11] = [
    ("auto", "Automatisch (adaptief)"),
    ("1x1", "Sjabloon 1×1"),
    ("2x2", "Sjabloon 2×2"),
    ("3x3", "Sjabloon 3×3"),
    ("4x4", "Sjabloon 4×4"),
    ("2+1", "Sjabloon 2+1"),
    ("12+1", "Sjabloon 12+1"),
    ("5+1", "Sjabloon 5+1"),
    ("7+1", "Sjabloon 7+1"),
    ("5x5", "Sjabloon 5×5"),
    ("custom", "Aangepast raster…"),
];

pub struct Stream {
    pub camera: Camera,
    pub frame: Arc<Mutex<Vec<u8>>>,
    preview_requested: AtomicBool,
    preview: Mutex<Option<eframe::egui::ColorImage>>,
    pub alive: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    pub recording: Arc<Mutex<Option<Child>>>,
}

impl Stream {
    pub fn take_preview(&self) -> Option<eframe::egui::ColorImage> {
        self.preview_requested.store(true, Ordering::Relaxed);
        self.preview.lock().expect("camera preview").take()
    }

    fn publish_frame(&self, jpeg: Vec<u8>) {
        // Decode only on the camera worker, at most once per incoming image.
        if self.preview_requested.swap(false, Ordering::Relaxed)
            && let Ok(decoded) = image::load_from_memory(&jpeg)
        {
            let rgba = decoded.into_rgba8();
            let preview = eframe::egui::ColorImage::from_rgba_unmultiplied(
                [rgba.width() as usize, rgba.height() as usize],
                rgba.as_raw(),
            );
            *self.preview.lock().expect("camera preview") = Some(preview);
        }
        *self.frame.lock().expect("camera frame") = jpeg;
    }

    pub fn frame(&self) -> Vec<u8> {
        self.frame.lock().expect("camera frame").clone()
    }
}

#[derive(Clone)]
pub struct Manager {
    streams: Arc<Mutex<Vec<Arc<Stream>>>>,
    stop: Arc<AtomicBool>,
    web_stop: Arc<AtomicBool>,
    pub web_url: Arc<Mutex<Option<String>>>,
}

impl Default for Manager {
    fn default() -> Self {
        Self::new()
    }
}

impl Manager {
    pub fn new() -> Self {
        Self {
            streams: Arc::new(Mutex::new(Vec::new())),
            stop: Arc::new(AtomicBool::new(false)),
            web_stop: Arc::new(AtomicBool::new(false)),
            web_url: Arc::new(Mutex::new(None)),
        }
    }

    pub fn start(&self, log: &Logger) -> Result<()> {
        if self.active() {
            anyhow::bail!("het dashboard draait al");
        }
        let ffmpeg_path = ffmpeg::path()?.clone();
        self.stop.store(false, Ordering::Relaxed);
        let mut streams = self.streams.lock().expect("camera streams");
        streams.clear();
        for mut camera in cameras().into_iter().filter(|camera| camera.aan) {
            if camera.camera_type == "nest" {
                match nest::generate_rtsp(&camera.device_id) {
                    Ok((url, extension)) => {
                        camera.url = url;
                        spawn_keepalive(
                            camera.device_id.clone(),
                            extension,
                            self.stop.clone(),
                            log.clone(),
                        );
                    }
                    Err(error) => {
                        log.log(
                            format!("Nest-stream '{}': {error}", camera.naam),
                            LogLevel::Error,
                        );
                        continue;
                    }
                }
            } else if camera.camera_type == "onvif" {
                match onvif::profiles(
                    &camera.ip,
                    camera.poort,
                    &camera.gebruiker,
                    &camera.wachtwoord,
                )
                .and_then(|profiles| {
                    onvif::stream_url(
                        profiles.first().context("geen profielen")?,
                        &camera.gebruiker,
                        &camera.wachtwoord,
                    )
                }) {
                    Ok(url) => camera.url = url,
                    Err(error) => {
                        log.log(
                            format!("ONVIF-camera '{}' overgeslagen: {error}", camera.naam),
                            LogLevel::Warning,
                        );
                        continue;
                    }
                }
            }
            if camera.url.is_empty() {
                continue;
            }
            streams.push(spawn_stream(
                camera,
                self.stop.clone(),
                log.clone(),
                ffmpeg_path.clone(),
            ));
        }
        if streams.is_empty() {
            anyhow::bail!("geen actieve camera's beschikbaar");
        }
        log.log(
            format!("Dashboard gestart met {} camera('s).", streams.len()),
            LogLevel::Success,
        );
        Ok(())
    }

    pub fn stop(&self, log: &Logger) {
        self.stop_web(log);
        self.stop.store(true, Ordering::Relaxed);
        for stream in self.streams.lock().expect("camera streams").drain(..) {
            if let Some(mut child) = stream.recording.lock().expect("recording").take() {
                let _ = child.kill();
            }
        }
        log.log("Dashboard gestopt.", LogLevel::Success);
    }

    pub fn active(&self) -> bool {
        !self.streams.lock().expect("camera streams").is_empty()
    }

    pub fn streams(&self) -> Vec<Arc<Stream>> {
        self.streams.lock().expect("camera streams").clone()
    }

    pub fn toggle_record(&self, index: usize, log: &Logger) -> Result<bool> {
        let streams = self.streams.lock().expect("camera streams");
        let stream = streams.get(index).context("camerastream ontbreekt")?;
        let mut current = stream.recording.lock().expect("recording");
        if let Some(mut child) = current.take() {
            child.kill().ok();
            log.log(
                format!("Opname gestopt: {}", stream.camera.naam),
                LogLevel::Success,
            );
            return Ok(false);
        }
        let path = recording_dir().join(format!(
            "{}_{}.mp4",
            safe_name(&stream.camera.naam),
            chrono::Local::now().format("%Y%m%d_%H%M%S")
        ));
        let path_text = path.display().to_string();
        let ffmpeg_path = ffmpeg::path()?;
        let child = hidden_command(&ffmpeg_path.display().to_string())
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-rtsp_transport",
                "tcp",
                "-i",
                &stream.camera.url,
                "-c",
                "copy",
                "-y",
                &path_text,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        *current = Some(child);
        log.log(
            format!("Opname gestart: {}", path.display()),
            LogLevel::Success,
        );
        Ok(true)
    }

    pub fn start_web(&self, log: &Logger) -> Result<()> {
        if self.web_url.lock().expect("web URL").is_some() {
            return Ok(());
        }
        if !self.active() {
            anyhow::bail!("start eerst het cameradashboard");
        }
        let server =
            Server::http(("0.0.0.0", WEB_PORT)).map_err(|error| anyhow::anyhow!("{error}"))?;
        self.web_stop.store(false, Ordering::Relaxed);
        let streams = self.streams.clone();
        let stop = self.web_stop.clone();
        thread::spawn(move || {
            loop {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let Some(request) = server
                    .recv_timeout(Duration::from_millis(100))
                    .ok()
                    .flatten()
                else {
                    continue;
                };
                let path = request.url();
                if path == "/" {
                    let count = streams.lock().expect("streams").len();
                    let images = (0..count)
                        .map(|i| format!(r#"<img src="/stream/{i}" alt="Camera {}">"#, i + 1))
                        .collect::<String>();
                    let html = format!(
                        r#"<!doctype html><html><head><meta name="viewport" content="width=device-width"><title>Eufy camera's</title><style>html,body{{margin:0;background:#000;color:#fff;height:100%;overflow:hidden}}.grid{{display:grid;grid-template-columns:repeat({},1fr);height:100%;gap:4px}}img{{width:100%;height:100%;object-fit:contain;background:#000}}</style></head><body><div class="grid">{images}</div><script>setInterval(()=>document.querySelectorAll("img").forEach(x=>x.src=x.src.split("?")[0]+"?t="+Date.now()),150)</script></body></html>"#,
                        (count as f32).sqrt().ceil().max(1.0) as usize
                    );
                    let _ = request.respond(
                        Response::from_string(html)
                            .with_header(header("Content-Type: text/html; charset=utf-8")),
                    );
                } else if let Some(index) = path
                    .strip_prefix("/stream/")
                    .and_then(|value| value.split('?').next())
                    .and_then(|value| value.parse::<usize>().ok())
                {
                    let frame = streams
                        .lock()
                        .expect("streams")
                        .get(index)
                        .map(|stream| stream.frame())
                        .unwrap_or_default();
                    let _ = request.respond(
                        Response::from_data(frame).with_header(header("Content-Type: image/jpeg")),
                    );
                } else {
                    let _ = request.respond(Response::empty(404));
                }
            }
        });
        let url = format!("http://{}:{WEB_PORT}", crate::upnp::local_ip());
        *self.web_url.lock().expect("web URL") = Some(url.clone());
        log.log(
            format!("Eufy-webviewer gestart op {url}"),
            LogLevel::Success,
        );
        Ok(())
    }

    pub fn stop_web(&self, log: &Logger) {
        if self.web_url.lock().expect("web URL").take().is_some() {
            self.web_stop.store(true, Ordering::Relaxed);
            log.log("Eufy-webviewer gestopt.", LogLevel::Success);
        }
    }
}

fn spawn_keepalive(device_id: String, mut extension: String, stop: Arc<AtomicBool>, log: Logger) {
    thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_secs(240));
            if stop.load(Ordering::Relaxed) {
                break;
            }
            match nest::extend_rtsp(&device_id, &extension) {
                Ok(next) => extension = next,
                Err(error) => log.log(
                    format!("Nest-stream verlengen mislukt: {error}"),
                    LogLevel::Warning,
                ),
            }
        }
    });
}

fn spawn_stream(
    camera: Camera,
    global_stop: Arc<AtomicBool>,
    log: Logger,
    ffmpeg_path: PathBuf,
) -> Arc<Stream> {
    let stream = Arc::new(Stream {
        camera,
        frame: Arc::new(Mutex::new(Vec::new())),
        preview_requested: AtomicBool::new(false),
        preview: Mutex::new(None),
        alive: Arc::new(AtomicBool::new(false)),
        stop: global_stop,
        recording: Arc::new(Mutex::new(None)),
    });
    let worker = stream.clone();
    thread::spawn(move || {
        loop {
            if worker.stop.load(Ordering::Relaxed) {
                break;
            }
            let mut child = match hidden_command(&ffmpeg_path.display().to_string())
                .args([
                    "-nostdin",
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-rtsp_transport",
                    "tcp",
                    "-i",
                    &worker.camera.url,
                    "-vf",
                    "fps=10,scale=960:-2",
                    "-f",
                    "image2pipe",
                    "-vcodec",
                    "mjpeg",
                    "pipe:1",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(child) => child,
                Err(error) => {
                    log.log(
                        format!("Camera '{}' starten mislukt: {error}", worker.camera.naam),
                        LogLevel::Error,
                    );
                    thread::sleep(Duration::from_secs(3));
                    continue;
                }
            };
            let mut stdout = child.stdout.take().expect("ffmpeg stdout");
            let mut buffer = Vec::new();
            let mut block = [0; 16 * 1024];
            worker.alive.store(true, Ordering::Relaxed);
            while !worker.stop.load(Ordering::Relaxed) {
                let Ok(count) = stdout.read(&mut block) else {
                    break;
                };
                if count == 0 {
                    break;
                }
                buffer.extend_from_slice(&block[..count]);
                while let Some(jpeg) = extract_jpeg(&mut buffer) {
                    worker.publish_frame(jpeg);
                }
            }
            worker.alive.store(false, Ordering::Relaxed);
            let _ = child.kill();
            thread::sleep(Duration::from_secs(3));
        }
    });
    stream
}

#[cfg(test)]
#[test]
fn dashboard_consumes_each_requested_preview_once() {
    let stream = Stream {
        camera: serde_json::from_str("{}").unwrap(),
        frame: Default::default(),
        preview_requested: AtomicBool::new(false),
        preview: Mutex::new(None),
        alive: Default::default(),
        stop: Default::default(),
        recording: Default::default(),
    };
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode(&[10, 20, 30], 1, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    stream.publish_frame(jpeg.clone());
    assert!(stream.take_preview().is_none());
    stream.publish_frame(jpeg.clone());
    assert_eq!(stream.take_preview().unwrap().size, [1, 1]);
    assert!(stream.take_preview().is_none());
    assert_eq!(stream.frame(), jpeg);
}

fn extract_jpeg(buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    let start = buffer.windows(2).position(|pair| pair == [0xff, 0xd8])?;
    if start > 0 {
        buffer.drain(..start);
    }
    let end = buffer.windows(2).position(|pair| pair == [0xff, 0xd9])? + 2;
    Some(buffer.drain(..end).collect())
}

fn header(raw: &str) -> Header {
    let (name, value) = raw.split_once(':').expect("header separator");
    Header::from_bytes(name.trim().as_bytes(), value.trim().as_bytes()).expect("header")
}

fn safe_name(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| if "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    let safe = safe.trim();
    if safe.is_empty() {
        "camera".into()
    } else {
        safe.into()
    }
}

pub fn recording_dir() -> PathBuf {
    let path = data_dir().join("opnames");
    let _ = fs::create_dir_all(&path);
    path
}

pub fn recordings() -> Vec<PathBuf> {
    fs::read_dir(recording_dir())
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("mp4" | "avi" | "mkv")
            )
        })
        .collect()
}

pub const ONVIF_INSTRUCTIONS: &str = "ONVIF-camera toevoegen\n\n1. Zoek het IP-adres van de camera.\n2. Schakel ONVIF op de camera in.\n3. Noteer gebruikersnaam en wachtwoord.\n4. Vul IP, poort en inloggegevens in. De app vraagt het eerste videoprofiel en de RTSP-stream automatisch op.\n\nOndersteunt onder andere Hikvision, Dahua, Reolink, Foscam, TP-Link Tapo en veel andere ONVIF-camera's.";
