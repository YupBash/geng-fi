//! Unobtrusive toasts: hairline pills at the bottom right, a few seconds,
//! click to dismiss.

use crate::theme::{self, Icon, palette};
use egui::{Align2, Area, CornerRadius, Frame, Id, Margin, Order, Sense, Stroke, vec2};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Maximum number of toasts kept at once (older ones are dropped).
pub const MAX_TOASTS: usize = 4;
/// How long a toast stays visible.
pub const TOAST_TTL: Duration = Duration::from_millis(4500);

/// Severity of a toast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Error,
}

#[derive(Clone, Debug)]
struct Toast {
    text: String,
    kind: ToastKind,
    created: Instant,
}

/// Bounded toast queue.
#[derive(Debug, Default)]
pub struct Toasts {
    items: VecDeque<Toast>,
}

impl Toasts {
    /// Adds a toast; identical consecutive messages are merged (timer refreshed).
    pub fn push(&mut self, kind: ToastKind, text: impl Into<String>, now: Instant) {
        let text = text.into();
        if text.trim().is_empty() {
            return;
        }
        if let Some(last) = self.items.back_mut()
            && last.text == text
        {
            last.created = now;
            return;
        }
        self.items.push_back(Toast { text, kind, created: now });
        while self.items.len() > MAX_TOASTS {
            self.items.pop_front();
        }
    }

    /// Drops expired toasts and returns the delay until the next expiry.
    pub fn expire(&mut self, now: Instant) -> Option<Duration> {
        self.items.retain(|t| now.duration_since(t.created) < TOAST_TTL);
        self.items.iter().map(|t| TOAST_TTL.saturating_sub(now.duration_since(t.created))).min()
    }

    /// Paints the toasts above the player bar (`bottom_offset` points from the bottom).
    pub fn show(&mut self, ctx: &egui::Context, bottom_offset: f32) {
        let now = Instant::now();
        if let Some(next) = self.expire(now) {
            ctx.request_repaint_after(next);
        }
        let mut dismissed = None;
        let mut offset = bottom_offset + 16.0;
        for (i, toast) in self.items.iter().enumerate().rev() {
            let area = Area::new(Id::unique(("toast", i)))
                .order(Order::Tooltip)
                .anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -offset))
                .interactable(true);
            let response = area.show(ctx, |ui| {
                let accent = match toast.kind {
                    ToastKind::Info => palette::text_dim(),
                    ToastKind::Error => palette::danger(),
                };
                // A hairline pill; errors get a red glyph, infos stay neutral.
                Frame::new()
                    .fill(palette::raised())
                    .stroke(Stroke::new(1.0, palette::hairline_strong()))
                    .corner_radius(CornerRadius::same(theme::RADIUS_PILL))
                    .inner_margin(Margin::symmetric(16, 8))
                    .shadow(ctx.global_style().visuals.popup_shadow)
                    .show(ui, |ui| {
                        ui.set_max_width(380.0);
                        ui.horizontal(|ui| {
                            let icon = if toast.kind == ToastKind::Error { Icon::Warning } else { Icon::Info };
                            ui.label(egui::RichText::new(icon.glyph()).font(theme::icon_font(13.0)).color(accent));
                            let text = egui::RichText::new(&toast.text)
                                .font(theme::regular(theme::size::SECONDARY + 0.5))
                                .color(palette::text());
                            ui.add(egui::Label::new(text).wrap());
                        });
                    })
                    .response
                    .interact(Sense::click())
            });
            if response.inner.clicked() {
                dismissed = Some(i);
            }
            offset += response.response.rect.height() + 8.0;
        }
        if let Some(i) = dismissed {
            self.items.remove(i);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_and_expiring() {
        let t0 = Instant::now();
        let mut toasts = Toasts::default();
        for i in 0..10 {
            toasts.push(ToastKind::Info, format!("m{i}"), t0);
        }
        assert_eq!(toasts.items.len(), MAX_TOASTS);
        toasts.push(ToastKind::Error, "m9", t0 + Duration::from_secs(1));
        assert_eq!(toasts.items.len(), MAX_TOASTS, "duplicate merged");
        toasts.push(ToastKind::Info, "   ", t0);
        assert_eq!(toasts.items.len(), MAX_TOASTS, "blank ignored");
        let next = toasts.expire(t0 + Duration::from_secs(2)).expect("still visible");
        assert!(next <= TOAST_TTL);
        assert_eq!(toasts.expire(t0 + Duration::from_secs(60)), None);
        assert!(toasts.items.is_empty());
    }
}
