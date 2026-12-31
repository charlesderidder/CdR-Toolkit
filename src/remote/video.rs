use super::*;
use std::io::Write;
use std::process::{Child, Stdio};
use std::sync::OnceLock;
use tokio::runtime::Runtime;
use webrtc::{
    api::{
        APIBuilder,
        interceptor_registry::register_default_interceptors,
        media_engine::{MIME_TYPE_H264, MediaEngine},
    },
    interceptor::registry::Registry,
    media::Sample,
    peer_connection::{
        peer_connection_state::RTCPeerConnectionState as Status,
        sdp::session_description::RTCSessionDescription,
    },
    rtp_transceiver::rtp_codec::RTCRtpCodecCapability,
    track::track_local::track_local_static_sample::TrackLocalStaticSample,
};

fn runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| Runtime::new().expect("WebRTC runtime"))
}

pub(super) struct Video {
    track: Arc<TrackLocalStaticSample>,
    viewers: AtomicUsize,
    pub encoder: Mutex<&'static str>,
    pub jpeg: Mutex<Option<Instant>>,
    pub bytes: AtomicU64,
}

impl Default for Video {
    fn default() -> Self {
        Self {
            track: Arc::new(TrackLocalStaticSample::new(
                RTCRtpCodecCapability {
                    mime_type: MIME_TYPE_H264.into(),
                    clock_rate: 90000,
                    sdp_fmtp_line:
                        "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f"
                            .into(),
                    ..Default::default()
                },
                "desktop".into(),
                "cdr".into(),
            )),
            viewers: 0.into(),
            encoder: Mutex::new(""),
            jpeg: Mutex::new(None),
            bytes: 0.into(),
        }
    }
}
impl Video {
    pub fn request_jpeg(&self) {
        *self.jpeg.lock().unwrap() = Some(Instant::now())
    }
    pub fn needs_jpeg(&self) -> bool {
        self.jpeg
            .lock()
            .unwrap()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
    }
    pub fn active(&self) -> bool {
        self.viewers.load(Ordering::Acquire) > 0
    }
}

pub(super) fn answer(
    state: Arc<RemoteState>,
    request: &mut Request,
) -> Result<RTCSessionDescription> {
    let token = cookie_token(request).context("sessie")?.to_owned();
    let offer: RTCSessionDescription =
        serde_json::from_reader(request.as_reader().take(128 * 1024))?;
    runtime().block_on(async move {
        let mut engine = MediaEngine::default();
        engine.register_default_codecs()?;
        let registry = register_default_interceptors(Registry::new(), &mut engine)?;
        let api = APIBuilder::new()
            .with_media_engine(engine)
            .with_interceptor_registry(registry)
            .build();
        let pc = Arc::new(api.new_peer_connection(Default::default()).await?);
        let setup = async {
            let sender = pc.add_track(state.video.track.clone()).await?;
            pc.set_remote_description(offer).await?;
            let answer = pc.create_answer(None).await?;
            let mut gather = pc.gathering_complete_promise().await;
            pc.set_local_description(answer).await?;
            gather.recv().await;
            Ok::<_, anyhow::Error>((pc.local_description().await.context("SDP")?, sender))
        };
        let (answer, sender) = match tokio::time::timeout(Duration::from_secs(6), setup).await {
            Ok(Ok(pair)) => pair,
            error => {
                let _ = pc.close().await;
                return Err(error
                    .err()
                    .map(anyhow::Error::from)
                    .unwrap_or_else(|| anyhow::anyhow!("Geen compatibel videoaanbod")));
            }
        };
        tokio::spawn(async move {
            let mut buf = [0; 1600];
            while sender.read(&mut buf).await.is_ok() {}
        });
        tokio::spawn(async move {
            let mut last = Instant::now();
            let mut counted = false;
            while !state.stop.load(Ordering::Acquire)
                && state
                    .sessions
                    .lock()
                    .unwrap()
                    .get(&token)
                    .is_some_and(|s| s.expires > Instant::now())
            {
                match pc.connection_state() {
                    Status::Connected => {
                        last = Instant::now();
                        if !counted {
                            state.video.viewers.fetch_add(1, Ordering::Release);
                            counted = true;
                        }
                    }
                    Status::Failed | Status::Closed => break,
                    _ if last.elapsed() > Duration::from_secs(12) => break,
                    _ => {}
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            if counted {
                state.video.viewers.fetch_sub(1, Ordering::Release);
            }
            let _ = pc.close().await;
        });
        Ok(answer)
    })
}

const CODECS: [&str; 4] = ["h264_nvenc", "h264_qsv", "h264_amf", "libx264"];
pub(super) struct Encoder {
    child: Child,
    format: (u32, u32, usize),
}
impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Encoder {
    pub fn feed(
        slot: &mut Option<Self>,
        index: &mut usize,
        state: &RemoteState,
        image: &DynamicImage,
    ) -> Result<()> {
        let quality = state.jpeg_quality.load(Ordering::Relaxed);
        let format = (image.width(), image.height(), quality);
        if slot.as_ref().is_none_or(|enc| enc.format != format) {
            *slot = None;
            let codec = CODECS[*index];
            let mut cmd = crate::process::hidden_command(&crate::ffmpeg::path()?.to_string_lossy());
            cmd.args([
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                &format!("{}x{}", format.0, format.1),
                "-r",
                "30",
                "-i",
                "pipe:0",
                "-vf",
                "pad=ceil(iw/2)*2:ceil(ih/2)*2,format=nv12",
                "-c:v",
                codec,
            ]);
            match codec {
                "h264_nvenc" => cmd.args(["-preset", "p1", "-tune", "ull", "-zerolatency", "1"]),
                "h264_qsv" => cmd.args([
                    "-preset",
                    "veryfast",
                    "-async_depth",
                    "1",
                    "-look_ahead",
                    "0",
                ]),
                "h264_amf" => cmd.args(["-usage", "ultralowlatency"]),
                _ => cmd.args(["-preset", "ultrafast", "-tune", "zerolatency"]),
            };
            let mut child = cmd
                .args([
                    "-profile:v",
                    "baseline",
                    "-bf",
                    "0",
                    "-g",
                    "30",
                    "-b:v",
                    match quality {
                        35 => "2M",
                        75 => "10M",
                        _ => "5M",
                    },
                    "-bsf:v",
                    "h264_metadata=aud=insert",
                    "-flush_packets",
                    "1",
                    "-f",
                    "h264",
                    "pipe:1",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            let mut reader = child.stdout.take().unwrap();
            let track = state.video.track.clone();
            thread::spawn(move || {
                let mut buf = [0; 65536];
                let mut stream = Vec::new();
                let mut last = Instant::now();
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let start = stream.len().saturating_sub(4);
                    stream.extend_from_slice(&buf[..n]);
                    let mut offset = 0;
                    for i in start..stream.len().saturating_sub(4) {
                        if i > 0 && stream[i..i + 4] == [0, 0, 0, 1] && stream[i + 4] & 31 == 9 {
                            let duration = last
                                .elapsed()
                                .clamp(Duration::from_millis(16), Duration::from_millis(200));
                            last = Instant::now();
                            let _ = runtime().block_on(track.write_sample(&Sample {
                                data: stream[offset..i].to_vec().into(),
                                duration,
                                ..Default::default()
                            }));
                            offset = i;
                        }
                    }
                    stream.drain(..offset);
                    if stream.len() > 16 * 1024 * 1024 {
                        break;
                    }
                }
            });
            *slot = Some(Self { child, format });
            *state.video.encoder.lock().unwrap() = codec;
        }
        if let Err(e) = slot
            .as_mut()
            .unwrap()
            .child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(image.as_bytes())
        {
            *slot = None;
            *index = (*index + 1).min(CODECS.len() - 1);
            *state.video.encoder.lock().unwrap() = "";
            return Err(e.into());
        }
        Ok(())
    }
}
