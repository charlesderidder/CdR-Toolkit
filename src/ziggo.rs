use std::process::Child;

use anyhow::Result;
use serde_json::json;
use tao::dpi::{LogicalPosition, LogicalSize, PhysicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use wry::{WebContext, WebViewBuilder};

use crate::config::{self, data_dir};
use crate::logger::{LogLevel, Logger};
use crate::process::hidden_command;

pub const TITLE: &str = "Ziggo TV — CdR Toolkit";
pub const URL: &str = "https://www.ziggogo.tv";
const ASPECT_WIDTH: u64 = 16;
const ASPECT_HEIGHT: u64 = 9;

fn lock_aspect_ratio(width: u32, height: u32, previous: PhysicalSize<u32>) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (width, height);
    }

    let width_ratio = width as u64 * ASPECT_HEIGHT;
    let height_ratio = height as u64 * ASPECT_WIDTH;
    if width_ratio.abs_diff(height_ratio) <= ASPECT_WIDTH {
        return (width, height);
    }

    if width.abs_diff(previous.width) >= height.abs_diff(previous.height) {
        (
            width,
            ((width as u64 * ASPECT_HEIGHT) / ASPECT_WIDTH).max(1) as u32,
        )
    } else {
        (
            ((height as u64 * ASPECT_WIDTH) / ASPECT_HEIGHT).max(1) as u32,
            height,
        )
    }
}

pub fn start(log: &Logger) -> Result<Child> {
    log.log("=== Ziggo TV starten ===", LogLevel::Step);
    let exe = std::env::current_exe()?;
    let child = hidden_command(&exe.display().to_string())
        .arg("--ziggo-viewer")
        .spawn()?;
    log.log(
        "Ziggo TV-viewer gestart in een eigen venster.",
        LogLevel::Success,
    );
    log.log(
        "Log in met je Ziggo-account; cookies en vensterpositie blijven bewaard.",
        LogLevel::Info,
    );
    Ok(child)
}

pub fn viewer() -> Result<()> {
    let event_loop = EventLoop::new();
    let saved = config::get("ziggo_geometry").unwrap_or_else(|| json!({}));
    let saved_width = saved
        .get("w")
        .and_then(|v| v.as_u64())
        .unwrap_or(1280)
        .clamp(320, 8192) as u32;
    let saved_height = saved
        .get("h")
        .and_then(|v| v.as_u64())
        .unwrap_or(720)
        .clamp(180, 8192) as u32;
    let (width, height) = lock_aspect_ratio(
        saved_width,
        saved_height,
        PhysicalSize::new(saved_width, saved_height),
    );
    let mut builder = WindowBuilder::new()
        .with_title(TITLE)
        .with_inner_size(LogicalSize::new(width as f64, height as f64))
        .with_min_inner_size(LogicalSize::new(320.0, 180.0))
        .with_always_on_top(config::get_bool("altijd_voorgrond", true));
    if let (Some(x), Some(y)) = (
        saved.get("x").and_then(|v| v.as_i64()),
        saved.get("y").and_then(|v| v.as_i64()),
    ) {
        builder = builder.with_position(LogicalPosition::new(x as f64, y as f64));
    }
    let window = builder.build(&event_loop)?;
    let mut context = WebContext::new(Some(data_dir().join("webview2")));
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(URL)
        .build(&window)?;
    let mut previous_size = window.inner_size();
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent { event, .. } = event {
            match event {
                WindowEvent::CloseRequested => {
                    let size = window.inner_size();
                    let position = window.outer_position().unwrap_or_default();
                    let scale = window.scale_factor();
                    let _ = config::set(
                        "ziggo_geometry",
                        json!({
                            "w": (size.width as f64 / scale) as u32,
                            "h": (size.height as f64 / scale) as u32,
                            "x": position.x,
                            "y": position.y
                        }),
                    );
                    *control_flow = ControlFlow::Exit;
                }
                WindowEvent::Resized(size) => {
                    let (width, height) = lock_aspect_ratio(size.width, size.height, previous_size);
                    previous_size = PhysicalSize::new(width, height);
                    if width != size.width || height != size.height {
                        window.set_inner_size(PhysicalSize::new(width, height));
                    }
                    let _ = webview.set_bounds(wry::Rect {
                        position: wry::dpi::PhysicalPosition::new(0, 0).into(),
                        size: PhysicalSize::new(width, height).into(),
                    });
                }
                _ => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use tao::dpi::PhysicalSize;

    use super::lock_aspect_ratio;

    #[test]
    fn resizing_width_adjusts_height_to_sixteen_nine() {
        assert_eq!(
            lock_aspect_ratio(1600, 720, PhysicalSize::new(1280, 720)),
            (1600, 900)
        );
    }

    #[test]
    fn resizing_height_adjusts_width_to_sixteen_nine() {
        assert_eq!(
            lock_aspect_ratio(1280, 800, PhysicalSize::new(1280, 720)),
            (1422, 800)
        );
    }

    #[test]
    fn saved_size_keeps_width_and_corrects_height() {
        assert_eq!(
            lock_aspect_ratio(1280, 800, PhysicalSize::new(1280, 800)),
            (1280, 720)
        );
    }
}
