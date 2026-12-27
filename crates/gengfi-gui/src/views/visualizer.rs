//! The visualizer page: the cover in the middle, breathing with the bass,
//! glowing bars all around that follow the frequencies, a liquid ring, slow
//! particles and the song's progress.

use crate::color;
use crate::format;
use crate::i18n::tr;
use crate::net::Msg;
use crate::theme::{self, palette};
use crate::views::Cx;
use crate::widgets::art;
use egui::{Color32, Pos2, Rect, Shape, Stroke, Ui, Vec2, pos2, vec2};
use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

/// Bands asked from the service; drawn mirrored, so twice as many bars.
pub const BANDS: usize = 64;
/// About 40 refreshes a second.
const INTERVAL: Duration = Duration::from_millis(25);
/// How much of the previous level stays each refresh (bars fall smoothly).
const DECAY: f32 = 0.86;
/// How fast the peak caps fall (per refresh).
const PEAK_FALL: f32 = 0.012;
const PARTICLES: usize = 90;

/// How the frequencies are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisualizerStyle {
    /// Bars all around the cover.
    #[default]
    Ring,
    /// Classic bars along the bottom.
    Bars,
    /// A glowing wave across the page.
    Wave,
    /// Circles pulsing out from the cover.
    Circles,
    /// A spiral of stars turning with the music.
    Galaxy,
    /// Bars from the top and the bottom, like a reflection.
    Mirror,
}

/// Where the visualizer's colors come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisualizerColors {
    /// The color of the song's cover.
    #[default]
    Cover,
    /// The theme's accent.
    Theme,
    /// Every color, turning slowly.
    Rainbow,
}

#[derive(Debug, Default)]
pub struct VisualizerPage {
    /// Shown color, gliding toward the cover's when the song changes.
    color: Option<Color32>,
    levels: Vec<f32>,
    peaks: Vec<f32>,
    /// Smoothed bass level (0..=1), for the breathing cover.
    bass: f32,
    asked_at: Option<Instant>,
    waiting: bool,
}

impl VisualizerPage {
    /// A spectrum answer from the service.
    pub fn apply(&mut self, result: gengfi_model::Result<Vec<f32>>) {
        self.waiting = false;
        if let Ok(fresh) = result {
            self.levels = smooth(&self.levels, &fresh);
            self.peaks = peaks(&self.peaks, &self.levels);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let playing = cx.player.is_playing();
        if playing && !self.waiting && self.asked_at.is_none_or(|t| t.elapsed() >= INTERVAL) {
            self.waiting = true;
            self.asked_at = Some(Instant::now());
            cx.net.fetch(|c| Msg::Spectrum(c.spectrum(BANDS)));
        }
        if !playing {
            self.levels = smooth(&self.levels, &[]);
            self.peaks = peaks(&self.peaks, &self.levels);
        }
        let bass_now = self.levels.iter().take(6).sum::<f32>() / 6.0;
        self.bass = self.bass * 0.7 + bass_now * 0.3;
        ui.ctx().request_repaint_after(INTERVAL);

        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, egui::Sense::hover());
        let painter = ui.painter_at(area);
        let t = ui.input(|i| i.time) as f32;
        let track = cx.player.current_track().cloned();
        let (style, colors) = (cx.prefs.visualizer_style, cx.prefs.visualizer_colors);
        let target = match colors {
            VisualizerColors::Cover => match track.as_ref().and_then(|s| cx.art.accent(&s.thumbnails)) {
                Some(Some(c)) => vivid(c),
                // A black-and-white cover: white bars (black on a light theme),
                // not the theme's color.
                Some(None) => neutral(),
                // Still decoding: keep the color shown.
                None => self.color.unwrap_or_else(palette::accent),
            },
            VisualizerColors::Theme => palette::accent(),
            VisualizerColors::Rainbow => color::from_hsl(t * 25.0 / 360.0, 0.8, 0.62),
        };
        let accent = match self.color {
            Some(c) if colors != VisualizerColors::Rainbow => color::lerp(c, target, 0.06),
            _ => target,
        };
        if accent != target {
            ui.ctx().request_repaint();
        }
        self.color = Some(accent);
        let (h, s, l) = color::to_hsl(accent);
        // Two companions of the accent: a warmer and a lighter shade.
        let warm = color::from_hsl(h + 40.0 / 360.0, (s * 1.1).min(1.0), (l + 0.08).min(0.8));
        let light = color::lighten(accent, 0.35);

        // Backdrop: the cover, huge and dark, then a glow in the middle. The
        // page color first: while a new cover loads nothing flashes through.
        painter.rect_filled(area, 0.0, palette::bg());
        if let Some(song) = &track {
            let side = area.width().max(area.height()) * 1.15;
            let r = Rect::from_center_size(area.center(), Vec2::splat(side));
            let mut clipped = ui.new_child(egui::UiBuilder::new().max_rect(area));
            clipped.set_clip_rect(area);
            if art::paint_if_loaded(&clipped, cx.art, r, &song.thumbnails) {
                painter.rect_filled(area, 0.0, palette::bg().gamma_multiply(0.82));
            }
        }
        glow(&painter, area, accent.gamma_multiply(0.10 + 0.25 * self.bass));

        let size = area.width().min(area.height() - 120.0).max(240.0);
        let center = pos2(area.center().x, area.top() + (area.height() - 110.0) / 2.0 + 10.0);
        let breathe = 1.0 + 0.045 * self.bass;
        let cover_r = size * 0.21 * breathe;
        let ring_r = cover_r + 10.0;

        particles(&painter, center, size, t, self.bass, light);
        liquid_ring(&painter, center, cover_r + size * 0.20, &self.levels, t, warm.gamma_multiply(0.55));

        let rainbow = colors == VisualizerColors::Rainbow;
        let hue = |i: f32, count: f32| color::from_hsl(i / count + t * 30.0 / 360.0, 0.8, 0.62);
        match style {
            VisualizerStyle::Ring => {}
            VisualizerStyle::Bars => {
                let n = self.levels.len().max(1);
                let strip = Rect::from_min_max(
                    pos2(area.left() + 24.0, area.bottom() - area.height() * 0.32),
                    pos2(area.right() - 24.0, area.bottom() - 8.0),
                );
                let w = strip.width() / (n * 2) as f32;
                // Mirrored from the middle: bass in the centre.
                for (i, level) in self.levels.iter().enumerate() {
                    let tone = if rainbow { hue(i as f32, n as f32) } else { color::lerp(accent, light, *level * 0.7) };
                    let h = 3.0 + level * strip.height();
                    for side in [-1.0f32, 1.0] {
                        let x = strip.center().x + side * (i as f32 + 0.5) * w;
                        let bar =
                            Rect::from_center_size(pos2(x, strip.bottom() - h / 2.0), vec2((w - 2.0).max(1.5), h));
                        painter.rect_filled(bar.expand(2.0), 3.0, tone.gamma_multiply(0.10 + 0.2 * level));
                        painter.rect_filled(bar, 2.0, tone.gamma_multiply(0.6 + 0.4 * level));
                    }
                }
            }
            VisualizerStyle::Circles => {
                let n = self.levels.len().max(1);
                // Eight rings, each following a slice of the spectrum.
                for k in 0..8 {
                    let lo = (k * n / 8).min(n - 1);
                    let hi = ((k + 1) * n / 8).clamp(lo + 1, n);
                    let level = self.levels.get(lo..hi).map_or(0.0, |s| s.iter().sum::<f32>() / s.len().max(1) as f32);
                    let r = cover_r + 30.0 + k as f32 * size * 0.045 + level * size * 0.05;
                    let tone = if rainbow { hue(k as f32, 8.0) } else { color::lerp(accent, light, k as f32 / 8.0) };
                    painter.circle_stroke(
                        center,
                        r,
                        Stroke::new(6.0 + level * 10.0, tone.gamma_multiply(0.05 + 0.10 * level)),
                    );
                    painter.circle_stroke(
                        center,
                        r,
                        Stroke::new(1.2 + level * 3.0, tone.gamma_multiply(0.35 + 0.6 * level)),
                    );
                }
            }
            VisualizerStyle::Galaxy => {
                for i in 0..360 {
                    let f = i as f32 / 360.0;
                    let level = sample(&self.levels, f);
                    // Two arms winding out from the cover.
                    let arm = if i % 2 == 0 { 0.0 } else { PI };
                    let a = arm + f * TAU * 1.6 + t * (0.15 + 0.25 * self.bass);
                    let r = cover_r + 24.0 + f * size * 0.42 + level * 18.0;
                    let p = center + vec2(a.cos(), a.sin()) * r;
                    let tone = if rainbow { hue(f * 360.0, 360.0) } else { color::lerp(accent, light, level) };
                    // A soft halo, then the star.
                    painter.circle_filled(p, 4.0 + level * 6.0, tone.gamma_multiply(0.06 + 0.12 * level));
                    painter.circle_filled(p, 1.8 + level * 3.5, tone.gamma_multiply(0.65 + 0.35 * level));
                }
            }
            VisualizerStyle::Mirror => {
                let n = self.levels.len().max(1);
                let w = (area.width() - 48.0) / (n * 2) as f32;
                let bw = (w - 2.0).max(1.5) / 2.0;
                let reach = area.height() * 0.22;
                for (i, level) in self.levels.iter().enumerate() {
                    let tone = if rainbow { hue(i as f32, n as f32) } else { color::lerp(accent, light, *level * 0.7) };
                    let h = 2.0 + level * reach;
                    for side in [-1.0f32, 1.0] {
                        let x = area.center().x + side * (i as f32 + 0.5) * w;
                        for (y, grow) in [(area.top() + 8.0, 1.0f32), (area.bottom() - 8.0, -1.0)] {
                            let bar = Rect::from_two_pos(pos2(x - bw, y), pos2(x + bw, y + grow * h));
                            painter.rect_filled(bar, 2.0, tone.gamma_multiply(0.45 + 0.5 * level));
                        }
                    }
                }
            }
            VisualizerStyle::Wave => {
                let n = 120;
                let y0 = area.bottom() - area.height() * 0.16;
                for layer in 0..3 {
                    let k = layer as f32;
                    let pts: Vec<Pos2> = (0..=n)
                        .map(|i| {
                            let x = i as f32 / n as f32;
                            // Bass in the middle, highs at both ends.
                            let level = sample(&self.levels, (x * 2.0 - 1.0).abs());
                            let y = y0
                                - level
                                    * area.height()
                                    * (0.22 - k * 0.05)
                                    * (x * 5.0 + t * (1.4 + k * 0.6)).sin().abs().max(0.35);
                            pos2(area.left() + x * area.width(), y)
                        })
                        .collect();
                    let tone = if rainbow { hue(k * 40.0, 120.0) } else { [accent, warm, light][layer] };
                    painter.add(Shape::line(pts.clone(), Stroke::new(8.0, tone.gamma_multiply(0.10))));
                    painter.add(Shape::line(pts, Stroke::new(2.2, tone.gamma_multiply(0.85 - k * 0.2))));
                }
            }
        }

        // Bars: mirrored, slowly turning, glowing.
        let spin = t * 0.08;
        let base = ring_r + 8.0;
        let reach = size * 0.24;
        let count = bars(&self.levels).len().max(1) as f32;
        let ring = if style == VisualizerStyle::Ring { bars(&self.levels) } else { Vec::new() };
        for (i, (angle, level)) in ring.into_iter().enumerate() {
            let a = angle + spin;
            let dir = vec2(a.cos(), a.sin());
            let start = center + dir * base;
            let end = start + dir * (3.0 + level * reach);
            let tone = color::lerp(accent, warm, (i as f32 / count * 2.0 - 1.0).abs());
            let tone = if rainbow { hue(i as f32, count) } else { color::lerp(tone, light, level * 0.6) };
            painter.line_segment([start, end], Stroke::new(7.0, tone.gamma_multiply(0.12 + 0.25 * level)));
            painter.line_segment([start, end], Stroke::new(2.6, tone.gamma_multiply(0.55 + 0.45 * level)));
            painter.circle_filled(end, 1.5, tone);
        }
        // Peak caps.
        let caps = if style == VisualizerStyle::Ring { bars(&self.peaks) } else { Vec::new() };
        for (angle, peak) in caps {
            if peak < 0.03 {
                continue;
            }
            let a = angle + spin;
            let p = center + vec2(a.cos(), a.sin()) * (base + 6.0 + peak * reach);
            painter.circle_filled(p, 1.6, light.gamma_multiply(0.8));
        }

        // Cover with a soft halo and the song's progress around it.
        for k in 1..=4 {
            let k = k as f32;
            painter.circle_filled(center, cover_r + k * 6.0, accent.gamma_multiply(0.05 * (1.0 + self.bass) / k));
        }
        match &track {
            Some(song) => {
                let r = Rect::from_center_size(center, Vec2::splat(cover_r * 2.0));
                art::paint(ui, cx.art, r, &song.thumbnails, 255, &song.title);
            }
            None => {
                painter.circle_filled(center, cover_r, palette::current().surface);
                painter.text(
                    center,
                    egui::Align2::CENTER_CENTER,
                    "♪",
                    theme::display(theme::fonts::snap_coarse(cover_r * 0.6)),
                    palette::text_faint(),
                );
            }
        }
        painter.circle_stroke(center, ring_r, Stroke::new(2.0, palette::hairline()));
        let done = progress(cx);
        if done > 0.0 {
            arc(&painter, center, ring_r, -PI / 2.0, -PI / 2.0 + TAU * done, Stroke::new(3.0, light));
        }

        controls(ui, cx, area);

        // Title, artist and times.
        let text_y = (center.y + size * 0.5).min(area.bottom() - 80.0);
        match &track {
            Some(song) => {
                painter.text(
                    pos2(center.x, text_y),
                    egui::Align2::CENTER_TOP,
                    format::ellipsize(&song.title, 60),
                    theme::display(theme::size::PAGE_TITLE),
                    palette::text(),
                );
                painter.text(
                    pos2(center.x, text_y + 34.0),
                    egui::Align2::CENTER_TOP,
                    format::ellipsize(&format::artists(&song.artists), 70),
                    theme::regular(theme::size::BODY),
                    palette::text_dim(),
                );
                let (elapsed, total) = format::progress(cx.player.position(cx.now_ms), cx.player.snapshot.duration_ms);
                painter.text(
                    pos2(center.x, text_y + 58.0),
                    egui::Align2::CENTER_TOP,
                    format!("{elapsed}  ·  {total}"),
                    theme::regular(theme::size::CAPTION),
                    palette::text_faint(),
                );
            }
            None => {
                painter.text(
                    pos2(center.x, text_y),
                    egui::Align2::CENTER_TOP,
                    tr("Play a song to see it come alive"),
                    theme::regular(theme::size::BODY),
                    palette::text_dim(),
                );
            }
        }
    }
}

/// White on a dark page, near black on a light one.
fn neutral() -> Color32 {
    let (_, _, l) = color::to_hsl(palette::bg());
    if l < 0.5 { Color32::from_gray(232) } else { Color32::from_gray(28) }
}

/// A cover color bright and lively enough to glow on a dark page.
fn vivid(c: Color32) -> Color32 {
    let (h, s, l) = color::to_hsl(c);
    color::from_hsl(h, s.max(0.55), l.clamp(0.55, 0.72))
}

/// Style and color choices, top right of the page.
fn controls(ui: &mut Ui, cx: &mut Cx<'_>, area: Rect) {
    use crate::widgets::buttons::chip;
    let (style, colors) = (cx.prefs.visualizer_style, cx.prefs.visualizer_colors);
    let rect =
        Rect::from_min_max(pos2(area.right() - 760.0, area.top() + 12.0), pos2(area.right() - 16.0, area.top() + 80.0));
    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::top_down(egui::Align::Max)));
    c.horizontal(|ui| {
        for (s, label) in [
            (VisualizerStyle::Ring, tr("Ring")),
            (VisualizerStyle::Bars, tr("Bars")),
            (VisualizerStyle::Wave, tr("Wave")),
            (VisualizerStyle::Circles, tr("Circles")),
            (VisualizerStyle::Galaxy, tr("Galaxy")),
            (VisualizerStyle::Mirror, tr("Mirror")),
        ]
        .into_iter()
        .rev()
        {
            if chip(ui, label, style == s).clicked() && style != s {
                cx.emit(crate::views::Intent::SetVisualizer(s, colors));
            }
        }
    });
    c.add_space(6.0);
    c.horizontal(|ui| {
        for (k, label) in [
            (VisualizerColors::Cover, tr("Cover colors")),
            (VisualizerColors::Theme, tr("Theme color")),
            (VisualizerColors::Rainbow, tr("Rainbow")),
        ]
        .into_iter()
        .rev()
        {
            if chip(ui, label, colors == k).clicked() && colors != k {
                cx.emit(crate::views::Intent::SetVisualizer(style, k));
            }
        }
    });
}

fn progress(cx: &Cx<'_>) -> f32 {
    match cx.player.snapshot.duration_ms {
        Some(d) if d > 0 => (cx.player.position(cx.now_ms) as f32 / d as f32).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// A soft radial glow in the middle of `area` (a mesh: center color fading out).
fn glow(painter: &egui::Painter, area: Rect, color: Color32) {
    let mut mesh = egui::Mesh::default();
    let c = area.center();
    let r = area.width().max(area.height()) * 0.6;
    mesh.colored_vertex(c, color);
    let n = 48u32;
    for i in 0..=n {
        let a = i as f32 / n as f32 * TAU;
        mesh.colored_vertex(c + vec2(a.cos(), a.sin()) * r, Color32::TRANSPARENT);
    }
    for i in 1..=n {
        mesh.add_triangle(0, i, i + 1);
    }
    painter.add(Shape::mesh(mesh));
}

/// A closed, smooth ring whose radius swells with the levels.
fn liquid_ring(painter: &egui::Painter, center: Pos2, radius: f32, levels: &[f32], t: f32, color: Color32) {
    if levels.is_empty() {
        painter.circle_stroke(center, radius, Stroke::new(1.5, color.gamma_multiply(0.5)));
        return;
    }
    let n = 180;
    let points: Vec<Pos2> = (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * TAU;
            // The bands mirrored around the ring, blended between neighbours.
            let x = (a / TAU * 2.0).fract();
            let x = if x > 0.5 { 1.0 - x } else { x } * 2.0;
            let level = sample(levels, x);
            let wobble = (a * 3.0 + t * 0.9).sin() * 2.0;
            let turn = a - t * 0.05;
            center + vec2(turn.cos(), turn.sin()) * (radius + level * 26.0 + wobble)
        })
        .collect();
    painter.add(Shape::closed_line(points.clone(), Stroke::new(5.0, color.gamma_multiply(0.25))));
    painter.add(Shape::closed_line(points, Stroke::new(1.6, color)));
}

/// `levels` read at `x` (0..=1), linearly between bands.
fn sample(levels: &[f32], x: f32) -> f32 {
    if levels.is_empty() {
        return 0.0;
    }
    let f = x.clamp(0.0, 1.0) * (levels.len() - 1) as f32;
    let i = f.floor() as usize;
    let j = (i + 1).min(levels.len() - 1);
    levels[i] + (levels[j] - levels[i]) * (f - i as f32)
}

/// Slow dots around the circle, pushed out by the bass.
fn particles(painter: &egui::Painter, center: Pos2, size: f32, t: f32, bass: f32, color: Color32) {
    for i in 0..PARTICLES {
        let seed = i as f32 * 12.9898;
        let r0 = (seed.sin() * 43_758.547).fract().abs();
        let speed = 0.02 + 0.05 * (seed * 1.7).cos().abs();
        let a = r0 * TAU + t * speed * if i % 2 == 0 { 1.0 } else { -1.0 };
        let dist = size * (0.36 + 0.30 * (seed * 0.37).sin().abs()) * (1.0 + 0.12 * bass);
        let twinkle = 0.25 + 0.5 * ((t * (0.6 + r0) + seed).sin() * 0.5 + 0.5);
        let p = center + vec2(a.cos(), a.sin()) * dist;
        painter.circle_filled(p, 1.0 + 1.4 * r0, color.gamma_multiply(twinkle * (0.35 + 0.65 * bass)));
    }
}

fn arc(painter: &egui::Painter, center: Pos2, r: f32, from: f32, to: f32, stroke: Stroke) {
    let steps = ((to - from).abs() / TAU * 120.0).ceil().max(2.0) as usize;
    let points: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let a = from + (to - from) * i as f32 / steps as f32;
            center + vec2(a.cos(), a.sin()) * r
        })
        .collect();
    painter.add(Shape::line(points, stroke));
}

/// New levels rise at once and fall slowly; an empty `fresh` only falls.
fn smooth(old: &[f32], fresh: &[f32]) -> Vec<f32> {
    let n = old.len().max(fresh.len());
    if n == 0 {
        return Vec::new();
    }
    (0..n)
        .map(|i| {
            let o = old.get(i).copied().unwrap_or(0.0) * DECAY;
            o.max(fresh.get(i).copied().unwrap_or(0.0))
        })
        .collect()
}

/// Peak caps: pushed up by the bars, falling back slowly.
fn peaks(old: &[f32], levels: &[f32]) -> Vec<f32> {
    levels.iter().enumerate().map(|(i, &l)| (old.get(i).copied().unwrap_or(0.0) - PEAK_FALL).max(l)).collect()
}

/// (angle, level) of every bar: the bands go up the right side from the
/// bottom and mirror on the left, bass at the bottom.
fn bars(levels: &[f32]) -> Vec<(f32, f32)> {
    let n = levels.len();
    if n == 0 {
        return Vec::new();
    }
    let step = PI / n as f32;
    let bottom = PI / 2.0;
    levels
        .iter()
        .enumerate()
        .flat_map(|(i, &l)| {
            let off = (i as f32 + 0.5) * step;
            [(bottom - off, l), (bottom + off, l)]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_rise_at_once_and_fall_slowly() {
        let up = smooth(&[0.1, 0.9], &[0.8, 0.2]);
        assert_eq!(up[0], 0.8);
        assert!((up[1] - 0.9 * DECAY).abs() < 1e-6);
        let down = smooth(&up, &[]);
        assert!(down[0] < up[0] && down[0] > 0.5);
        assert!(smooth(&[], &[]).is_empty());
        let p = peaks(&[0.9], &[0.2]);
        assert!((p[0] - (0.9 - PEAK_FALL)).abs() < 1e-6, "caps fall slowly");
        assert_eq!(peaks(&[0.1], &[0.6]), [0.6]);
    }

    #[test]
    fn sampling_no_levels_yet_is_silence() {
        assert_eq!(sample(&[], 0.5), 0.0);
        assert_eq!(sample(&[0.4], 1.0), 0.4);
    }

    #[test]
    fn bars_mirror_around_the_vertical_and_sampling_blends() {
        let b = bars(&[0.5; 4]);
        assert_eq!(b.len(), 8);
        assert!(((b[0].0 + b[1].0) / 2.0 - PI / 2.0).abs() < 1e-5);
        assert!((sample(&[0.0, 1.0], 0.5) - 0.5).abs() < 1e-6);
        assert_eq!(sample(&[0.3], 0.9), 0.3);
    }
}
