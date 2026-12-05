//! Diagnostics: daemon memory/threads, audio buffer, stream, caches, network
//! and GUI memory. Refreshed every 2 s, only while the page is visible.

use crate::format;
use crate::i18n::{tr, trf};
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::sysmem;
use crate::theme::{self, FontReport, palette};
use crate::views::extensions::state_badge;
use crate::views::{Cx, Intent};
use crate::widgets::common;
use egui::{RichText, Ui, vec2};
use gengfi_model::diagnostics::Diagnostics;
use std::time::{Duration, Instant};

/// Refresh period while visible.
pub const REFRESH: Duration = Duration::from_secs(2);

/// GUI-side numbers shown next to the daemon's.
#[derive(Clone, Debug, Default)]
pub struct GuiStats {
    pub textures: usize,
    pub texture_bytes: u64,
    pub fonts: FontReport,
}

/// Diagnostics page state.
#[derive(Debug, Default)]
pub struct DiagnosticsPage {
    pub data: Loadable<Diagnostics>,
    last_request: Option<Instant>,
    in_flight: bool,
}

/// `true` when a refresh is due (`last` = time of the previous request).
pub fn refresh_due(last: Option<Instant>, in_flight: bool, now: Instant) -> bool {
    !in_flight && last.is_none_or(|t| now.duration_since(t) >= REFRESH)
}

impl DiagnosticsPage {
    /// Requests fresh numbers when due and schedules the next repaint.
    pub fn tick(&mut self, ctx: &egui::Context, net: &Net) {
        let now = Instant::now();
        if refresh_due(self.last_request, self.in_flight, now) {
            self.last_request = Some(now);
            self.in_flight = true;
            if self.data.ready().is_none() {
                self.data = Loadable::Loading;
            }
            net.fetch(|c| Msg::Diagnostics(c.diagnostics()));
        }
        let elapsed = self.last_request.map_or(Duration::ZERO, |t| now.duration_since(t));
        ctx.request_repaint_after(REFRESH.saturating_sub(elapsed).max(Duration::from_millis(100)));
    }

    pub fn apply(&mut self, result: gengfi_model::Result<Diagnostics>) {
        self.in_flight = false;
        match result {
            Ok(d) => self.data = Loadable::Ready(d),
            Err(e) => {
                if self.data.ready().is_none() {
                    self.data = Loadable::Failed(e.message);
                }
            }
        }
    }

    /// Forces an immediate refresh.
    pub fn reload(&mut self) {
        self.last_request = None;
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, gui: &GuiStats) {
        self.tick(ui.ctx(), cx.net);
        common::page_title(
            ui,
            tr("Diagnostics"),
            Some(tr("Live numbers, refreshed every 2 seconds while this page is open")),
        );
        let d = match &self.data {
            Loadable::Idle | Loadable::Loading => return common::loading(ui, tr("Collecting diagnostics…")),
            Loadable::Failed(e) => {
                if common::error_state(ui, e) {
                    cx.emit(Intent::Reload);
                }
                return;
            }
            Loadable::Ready(d) => d,
        };
        let columns = if ui.available_width() > 900.0 { 2 } else { 1 };
        ui.columns(columns, |cols| {
            let Some((first, rest)) = cols.split_first_mut() else { return };
            daemon_card(first, d);
            first.add_space(theme::GAP);
            audio_card(first, d);
            first.add_space(theme::GAP);
            stream_card(first, cx);
            let second = rest.first_mut().unwrap_or(first);
            if columns == 1 {
                second.add_space(theme::GAP);
            }
            network_card(second, d);
            second.add_space(theme::GAP);
            caches_card(second, d);
            second.add_space(theme::GAP);
            gui_card(second, gui);
            if !d.extensions.is_empty() {
                second.add_space(theme::GAP);
                extensions_card(second, d);
            }
        });
    }
}

fn card(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    common::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        common::card_title(ui, title);
        ui.add_space(6.0);
        body(ui);
    });
}

fn daemon_card(ui: &mut Ui, d: &Diagnostics) {
    card(ui, tr("Daemon process"), |ui| {
        let p = &d.process;
        common::kv_row(ui, tr("Version"), &d.version);
        common::kv_row(ui, "PID", &p.pid.to_string());
        common::kv_row(ui, tr("Uptime"), &format::uptime(d.uptime_secs));
        common::kv_row(ui, tr("Working set"), &format::bytes(p.working_set_bytes));
        common::kv_row(ui, tr("Peak working set"), &format::bytes(p.peak_working_set_bytes));
        common::kv_row(ui, tr("Private bytes"), &format::bytes(p.private_bytes));
        common::kv_row(ui, tr("Threads"), &p.thread_count.to_string());
        common::kv_row(ui, tr("Event clients"), &d.api_clients.to_string());
    });
}

fn audio_card(ui: &mut Ui, d: &Diagnostics) {
    card(ui, tr("Audio"), |ui| {
        let a = &d.audio;
        common::kv_row(ui, tr("Device"), a.device.as_deref().unwrap_or("–"));
        common::kv_row(ui, tr("Device open"), if a.device_open { "yes" } else { "no" });
        common::kv_row(
            ui,
            tr("Output format"),
            &trf(
                "{device_sample_rate} Hz, {device_channels} ch",
                &[
                    ("device_sample_rate", &a.device_sample_rate.to_string()),
                    ("device_channels", &a.device_channels.to_string()),
                ],
            ),
        );
        let source = a.source_sample_rate.map_or("–".to_owned(), |r| format!("{r} Hz"));
        common::kv_row(ui, tr("Source rate"), &source);
        common::kv_row(ui, tr("Resampling"), if a.resampling { "yes" } else { "no" });
        common::kv_row(ui, tr("Codec"), a.codec.as_deref().unwrap_or("–"));
        let fill = if a.buffer_capacity_ms > 0 { a.buffer_ms as f32 / a.buffer_capacity_ms as f32 } else { 0.0 };
        ui.horizontal(|ui| {
            ui.add_sized(vec2(170.0, 20.0), egui::Label::new(RichText::new(tr("Buffer")).color(palette::text_dim())));
            ui.add(
                egui::ProgressBar::new(fill.clamp(0.0, 1.0))
                    .desired_width(160.0)
                    .fill(palette::accent())
                    .text(format!("{} / {} ms", a.buffer_ms, a.buffer_capacity_ms)),
            );
        });
        let underruns = RichText::new(a.underruns.to_string()).color(if a.underruns > 0 {
            palette::danger()
        } else {
            palette::text()
        });
        ui.horizontal(|ui| {
            ui.add_sized(
                vec2(170.0, 20.0),
                egui::Label::new(RichText::new(tr("Underruns")).color(palette::text_dim())),
            );
            ui.label(underruns);
        });
        let downloaded = match a.stream_total_bytes {
            Some(t) => format!("{} / {}", format::bytes(a.stream_downloaded_bytes), format::bytes(t)),
            None => format::bytes(a.stream_downloaded_bytes),
        };
        common::kv_row(ui, tr("Downloaded"), &downloaded);
    });
}

fn stream_card(ui: &mut Ui, cx: &Cx<'_>) {
    card(ui, tr("Current stream"), |ui| match &cx.player.snapshot.stream {
        Some(s) => {
            common::kv_row(ui, tr("Codec"), &format!("{:?}", s.codec));
            common::kv_row(ui, tr("Bitrate"), &format::bitrate(s.bitrate));
            common::kv_row(ui, tr("Sample rate"), &s.sample_rate.map_or("–".to_owned(), |r| format!("{r} Hz")));
            common::kv_row(ui, tr("Channels"), &s.channels.map_or("–".to_owned(), |c| c.to_string()));
            common::kv_row(ui, tr("Resolver"), &s.resolver);
            common::kv_row(ui, tr("Normalization"), &format!("{:+.1} dB", s.gain_db));
            common::kv_row(ui, tr("From cache"), if s.cached { "yes" } else { "no" });
        }
        None => {
            ui.label(RichText::new(tr("No stream loaded.")).color(palette::text_dim()));
        }
    });
}

fn network_card(ui: &mut Ui, d: &Diagnostics) {
    card(ui, tr("Network"), |ui| {
        let n = &d.network;
        let status = RichText::new(if n.online { "online" } else { "offline" }).color(if n.online {
            palette::success()
        } else {
            palette::danger()
        });
        ui.horizontal(|ui| {
            ui.add_sized(vec2(170.0, 20.0), egui::Label::new(RichText::new(tr("Status")).color(palette::text_dim())));
            ui.label(status);
        });
        common::kv_row(ui, tr("Requests"), &n.requests.to_string());
        common::kv_row(ui, tr("Errors"), &n.errors.to_string());
        common::kv_row(ui, tr("Received"), &format::bytes(n.bytes_received));
        if let Some(e) = &n.last_error {
            ui.add(
                egui::Label::new(
                    RichText::new(trf("Last error: {e}", &[("e", &e.to_string())])).color(palette::text_faint()),
                )
                .wrap(),
            );
        }
    });
}

fn caches_card(ui: &mut Ui, d: &Diagnostics) {
    card(ui, tr("Caches"), |ui| {
        if d.caches.is_empty() {
            ui.label(RichText::new(tr("No cache statistics.")).color(palette::text_dim()));
            return;
        }
        egui::Grid::new("caches").num_columns(4).spacing(vec2(16.0, 6.0)).show(ui, |ui| {
            for h in [tr("Cache"), tr("Entries"), tr("Size"), tr("Hit rate")] {
                ui.label(RichText::new(h).font(theme::strong(theme::size::SECONDARY)).color(palette::text_dim()));
            }
            ui.end_row();
            for c in &d.caches {
                ui.label(&c.name);
                ui.label(c.entries.to_string());
                let size = if c.capacity_bytes > 0 {
                    format!("{} / {}", format::bytes(c.bytes), format::bytes(c.capacity_bytes))
                } else {
                    format::bytes(c.bytes)
                };
                ui.label(size);
                let total = c.hits + c.misses;
                ui.label(if total > 0 {
                    format!("{:.0} %", c.hits as f64 * 100.0 / total as f64)
                } else {
                    "–".into()
                });
                ui.end_row();
            }
        });
    });
}

fn gui_card(ui: &mut Ui, gui: &GuiStats) {
    card(ui, tr("This window (GUI)"), |ui| {
        match sysmem::current() {
            Some(m) => {
                common::kv_row(ui, tr("Working set"), &format::bytes(m.working_set_bytes));
                common::kv_row(ui, tr("Private bytes"), &format::bytes(m.private_bytes));
            }
            None => common::kv_row(ui, tr("Memory"), "unavailable"),
        }
        common::kv_row(ui, tr("Artwork textures"), &format!("{} ({})", gui.textures, format::bytes(gui.texture_bytes)));
        common::kv_row(ui, tr("Text font"), gui.fonts.text_font.as_deref().unwrap_or(tr("egui default")));
        common::kv_row(ui, tr("Icon font"), gui.fonts.icon_font.as_deref().unwrap_or(tr("emoji fallback")));
        common::kv_row(ui, tr("Title font"), gui.fonts.display_font.as_deref().unwrap_or(tr("text font")));
    });
}

fn extensions_card(ui: &mut Ui, d: &Diagnostics) {
    card(ui, tr("Extensions"), |ui| {
        for ext in &d.extensions {
            ui.horizontal(|ui| {
                let (label, color) = state_badge(ext.state);
                ui.add_sized(
                    vec2(170.0, 20.0),
                    egui::Label::new(RichText::new(&ext.name).color(palette::text_dim())).truncate(),
                );
                ui.label(RichText::new(label).color(color));
                if ext.events_dropped > 0 {
                    ui.label(
                        RichText::new(trf(
                            "{events_dropped} dropped",
                            &[("events_dropped", &ext.events_dropped.to_string())],
                        ))
                        .color(palette::text_faint()),
                    );
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_schedule() {
        let t0 = Instant::now();
        assert!(refresh_due(None, false, t0));
        assert!(!refresh_due(None, true, t0), "one request at a time");
        assert!(!refresh_due(Some(t0), false, t0 + Duration::from_millis(1500)));
        assert!(refresh_due(Some(t0), false, t0 + REFRESH));
    }
}
