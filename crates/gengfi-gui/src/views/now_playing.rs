//! Now Playing: big artwork, track details, stream info and (synced) lyrics.

use crate::format;
use crate::i18n::{tr, trf};
use crate::nav::Route;
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::Cx;
use crate::widgets::{art, buttons, common};
use egui::{Align, Layout, RichText, Sense, Ui, vec2};
use gengfi_model::{LyricLine, Lyrics, VideoId};

/// Lyrics text size and line height (points).
const LYRICS_SIZE: f32 = 17.0;
const LYRICS_LINE: f32 = 27.0;

/// Now Playing page state (lyrics of the current track).
#[derive(Debug, Default)]
pub struct NowPlayingPage {
    lyrics_for: Option<VideoId>,
    lyrics: Loadable<Option<Lyrics>>,
    last_line: Option<usize>,
}

/// Index of the synced line active at `position_ms`.
pub fn active_line(lines: &[LyricLine], position_ms: u64) -> Option<usize> {
    let idx = lines.partition_point(|l| l.start_ms <= position_ms);
    idx.checked_sub(1)
}

impl NowPlayingPage {
    /// Fetches the lyrics of `video` if they are not the ones loaded.
    pub fn ensure(&mut self, net: &Net, video: Option<&VideoId>) {
        let Some(video) = video else {
            self.lyrics_for = None;
            self.lyrics = Loadable::Idle;
            return;
        };
        if self.lyrics_for.as_ref() == Some(video) {
            return;
        }
        self.lyrics_for = Some(video.clone());
        self.lyrics = Loadable::Loading;
        self.last_line = None;
        let id = video.clone();
        net.fetch(move |c| {
            let result = c.lyrics(&id);
            Msg::Lyrics { video_id: id, result }
        });
    }

    pub fn apply(&mut self, video_id: &VideoId, result: gengfi_model::Result<Option<Lyrics>>) {
        if self.lyrics_for.as_ref() == Some(video_id) {
            self.lyrics = Loadable::from_result(result);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let Some(track) = cx.player.current_track().cloned() else {
            if common::empty_state_action(
                ui,
                Icon::Music,
                tr("Nothing is playing"),
                tr("Pick something from Home or Search."),
                tr("Search for music"),
            ) {
                cx.navigate(crate::nav::Route::Search);
            }
            return;
        };
        let wide = ui.available_width() > 860.0;
        let art_side = if wide {
            (ui.available_width() * 0.4).clamp(260.0, 420.0)
        } else {
            ui.available_width().clamp(200.0, 420.0)
        };
        let layout = if wide { Layout::left_to_right(Align::Min) } else { Layout::top_down(Align::Min) };
        ui.add_space(12.0);
        ui.with_layout(layout, |ui| {
            ui.vertical(|ui| {
                ui.set_width(art_side);
                art::square(ui, cx.art, &track.thumbnails, art_side, theme::RADIUS_ART, &track.title, Sense::hover());
                ui.add_space(20.0);
                ui.add(
                    egui::Label::new(RichText::new(&track.title).font(theme::display(theme::size::PAGE_TITLE))).wrap(),
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (i, a) in track.artists.iter().enumerate() {
                        if i > 0 {
                            ui.label(
                                RichText::new(", ").font(theme::regular(theme::size::BODY)).color(palette::text_dim()),
                            );
                        }
                        match &a.id {
                            Some(id) => {
                                if buttons::text_link(
                                    ui,
                                    &a.name,
                                    theme::regular(theme::size::BODY),
                                    palette::text_dim(),
                                )
                                .clicked()
                                {
                                    cx.navigate(Route::Artist(id.clone()));
                                }
                            }
                            None => {
                                ui.label(
                                    RichText::new(&a.name)
                                        .font(theme::regular(theme::size::BODY))
                                        .color(palette::text_dim()),
                                );
                            }
                        }
                    }
                });
                if let Some(album) = &track.album {
                    match &album.id {
                        Some(id) => {
                            if buttons::text_link(
                                ui,
                                &album.name,
                                theme::regular(theme::size::SECONDARY),
                                palette::text_faint(),
                            )
                            .clicked()
                            {
                                cx.navigate(Route::Album(id.clone()));
                            }
                        }
                        None => {
                            ui.label(RichText::new(&album.name).color(palette::text_faint()));
                        }
                    }
                }
                if let Some(stream) = &cx.player.snapshot.stream {
                    ui.add_space(10.0);
                    let mut parts = vec![format!("{:?}", stream.codec).to_uppercase(), format::bitrate(stream.bitrate)];
                    if let Some(sr) = stream.sample_rate {
                        parts.push(format!("{:.1} kHz", f64::from(sr) / 1000.0));
                    }
                    if stream.cached {
                        parts.push(tr("Cached").into());
                    }
                    common::meta_row(ui, &parts, palette::text_faint());
                }
                if let Some(err) = &cx.player.snapshot.error {
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(err).color(palette::danger())).wrap());
                }
            });
            ui.add_space(if wide { 48.0 } else { 20.0 });
            ui.vertical(|ui| {
                common::section_title(ui, tr("Lyrics"));
                self.lyrics_ui(ui, cx);
            });
        });
    }

    fn lyrics_ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        match &self.lyrics {
            Loadable::Idle | Loadable::Loading => common::loading(ui, tr("Looking for lyrics…")),
            Loadable::Failed(e) => {
                ui.label(
                    RichText::new(trf("Lyrics unavailable: {e}", &[("e", &e.to_string())])).color(palette::text_dim()),
                );
            }
            Loadable::Ready(None) => {
                ui.label(RichText::new(tr("No lyrics for this track.")).color(palette::text_dim()));
            }
            Loadable::Ready(Some(lyrics)) if !lyrics.synced.is_empty() => {
                let position = cx.player.position(cx.now_ms);
                let active = active_line(&lyrics.synced, position);
                let changed = active != self.last_line;
                self.last_line = active;
                for (i, line) in lyrics.synced.iter().enumerate() {
                    let (color, font) = match active {
                        Some(a) if a == i => (palette::text(), theme::strong(LYRICS_SIZE)),
                        Some(a) if i < a => (palette::text_faint(), theme::regular(LYRICS_SIZE)),
                        _ => (palette::text_dim(), theme::regular(LYRICS_SIZE)),
                    };
                    let text = if line.text.trim().is_empty() { "♪" } else { line.text.as_str() };
                    let rich = RichText::new(text).font(font).color(color).line_height(Some(LYRICS_LINE));
                    let r = ui.add(egui::Label::new(rich).wrap().sense(Sense::click()));
                    if changed && active == Some(i) {
                        r.scroll_to_me(Some(Align::Center));
                    }
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        cx.command(gengfi_model::Command::Seek { position_ms: line.start_ms });
                    }
                    ui.add_space(6.0);
                }
                source(ui, lyrics);
            }
            Loadable::Ready(Some(lyrics)) => {
                ui.spacing_mut().item_spacing = vec2(0.0, 4.0);
                let rich = RichText::new(&lyrics.text)
                    .font(theme::regular(LYRICS_SIZE))
                    .color(palette::text())
                    .line_height(Some(LYRICS_LINE));
                ui.add(egui::Label::new(rich).wrap());
                source(ui, lyrics);
            }
        }
    }
}

fn source(ui: &mut Ui, lyrics: &Lyrics) {
    if let Some(src) = lyrics.source.as_deref().filter(|s| !s.is_empty()) {
        ui.add_space(12.0);
        ui.label(RichText::new(src).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synced_line_lookup() {
        let lines: Vec<LyricLine> =
            [0u64, 1000, 5000].iter().map(|&s| LyricLine { start_ms: s, text: String::new() }).collect();
        assert_eq!(active_line(&lines, 0), Some(0));
        assert_eq!(active_line(&lines, 999), Some(0));
        assert_eq!(active_line(&lines, 1000), Some(1));
        assert_eq!(active_line(&lines, 60_000), Some(2));
        let late: Vec<LyricLine> = vec![LyricLine { start_ms: 2000, text: String::new() }];
        assert_eq!(active_line(&late, 1000), None);
        assert_eq!(active_line(&[], 1000), None);
    }
}
