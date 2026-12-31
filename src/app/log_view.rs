use super::*;

/// Cumulative row bottoms allow binary search even when messages wrap.
#[derive(Default)]
pub(super) struct LogView {
    events: Vec<LogEvent>,
    bottoms: Vec<f32>,
    width: f32,
    scale: f32,
}

impl LogView {
    pub fn push(&mut self, event: LogEvent) {
        self.events.push(event);
        if self.events.len() > MAX_LOG_LINES {
            self.events.drain(..1000);
            if let Some(&offset) = self.bottoms.get(999) {
                self.bottoms.drain(..1000);
                for y in &mut self.bottoms {
                    *y -= offset;
                }
            } else {
                self.bottoms.clear()
            }
        }
    }

    pub fn clear(&mut self) {
        self.events.clear();
        self.bottoms.clear();
    }

    pub fn text(&self) -> String {
        self.events
            .iter()
            .map(|event| format!("[{}] {}", event.timestamp, event.message))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn visible(&self, top: f32, bottom: f32) -> std::ops::Range<usize> {
        let start = self.bottoms.partition_point(|y| *y <= top);
        let end = (self.bottoms.partition_point(|y| *y < bottom) + 1).min(self.events.len());
        start..end
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let dark = ui.visuals().dark_mode;
        let muted = ui.visuals().weak_text_color();
        let normal = ui.visuals().text_color();
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::vertical()
            .id_salt("log-scroll")
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, viewport| {
                let width = ui.available_width().max(1.0);
                let scale = ui.ctx().pixels_per_point();
                if self.width != width || self.scale != scale {
                    self.width = width;
                    self.scale = scale;
                    self.bottoms.clear();
                }
                let painter = ui.painter().clone();
                let layout = |event: &LogEvent| {
                    let color = match event.level {
                        LogLevel::Info => normal,
                        LogLevel::Step => {
                            if dark {
                                Color32::LIGHT_BLUE
                            } else {
                                Color32::from_rgb(37, 99, 235)
                            }
                        }
                        LogLevel::Success => {
                            if dark {
                                Color32::LIGHT_GREEN
                            } else {
                                Color32::from_rgb(21, 128, 61)
                            }
                        }
                        LogLevel::Warning => {
                            if dark {
                                Color32::GOLD
                            } else {
                                Color32::from_rgb(161, 73, 8)
                            }
                        }
                        LogLevel::Error => {
                            if dark {
                                Color32::LIGHT_RED
                            } else {
                                Color32::from_rgb(200, 32, 32)
                            }
                        }
                    };
                    let mut job = egui::text::LayoutJob::default();
                    job.wrap.max_width = width;
                    job.append(
                        &format!("[{}] ", event.timestamp),
                        0.0,
                        egui::TextFormat::simple(egui::FontId::monospace(13.0), muted),
                    );
                    job.append(
                        &event.message,
                        0.0,
                        egui::TextFormat::simple(egui::FontId::proportional(14.0), color),
                    );
                    painter.layout_job(job)
                };
                for event in &self.events[self.bottoms.len()..] {
                    let y = self.bottoms.last().copied().unwrap_or_default();
                    self.bottoms.push(y + layout(event).size().y + 1.0);
                }
                let origin = ui.max_rect().min;
                for i in self.visible(viewport.top(), viewport.bottom()) {
                    let y = if i == 0 { 0.0 } else { self.bottoms[i - 1] };
                    let galley = layout(&self.events[i]);
                    let rect =
                        egui::Rect::from_min_size(origin + egui::vec2(0.0, y), galley.size());
                    ui.place(rect, egui::Label::new(galley).selectable(true));
                }
                ui.set_height(self.bottoms.last().copied().unwrap_or_default());
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(message: &str) -> LogEvent {
        LogEvent {
            timestamp: "12:53:49".into(),
            level: LogLevel::Info,
            message: message.into(),
        }
    }
    #[test]
    fn compact_log_wraps_and_scrolls() {
        let mut view = LogView::default();
        view.push(event("Eerste"));
        view.push(event("Tweede"));
        assert_eq!(view.text(), "[12:53:49] Eerste\n[12:53:49] Tweede");
        view.push(event(&"lange melding ".repeat(35)));
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(500.0, 250.0),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                view.show(ui);
            });
        });
        let height = view.bottoms[0];
        assert!((12.0..22.0).contains(&height));
        assert_eq!(view.bottoms[1], 2.0 * height);
        assert!(
            view.bottoms[2] > 3.0 * height,
            "width {} heights {:?}",
            view.width,
            view.bottoms
        );
        assert_eq!(view.visible(height, 2.0 * height), 1..2);
        view.clear();
        assert!(view.bottoms.is_empty());
    }
    #[test]
    fn compact_menu_keeps_buttons_clickable() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.spacing_mut().interact_size.y = 36.0;
                ui.spacing_mut().item_spacing.y = 8.0;
                compact_menu(ui.style_mut());
                let first = ui.button("Configuratiemap openen").rect;
                let next = ui.button("Afsluiten").rect;
                assert_eq!(first.height(), 24.0);
                assert_eq!(next.top() - first.top(), 26.0);
            });
        });
    }

    #[test]
    fn large_log_only_draws_the_viewport() {
        let mut view = LogView::default();
        for i in 1..=MAX_LOG_LINES {
            view.push(event("bericht"));
            view.bottoms.push(18.0 * i as f32);
        }
        assert_eq!(view.visible(45000.0, 45180.0), 2500..2510);
        view.push(event("nieuw"));
        assert_eq!(view.bottoms[0], 18.0);
        assert_eq!(view.bottoms.len() + 1, view.events.len());
    }
}
