//! Settings → Playback: crossfade, gapless, normalization, non-music skipping,
//! shuffle spreading, the 10-band equalizer, autoplay tuning and the blocklist.

use crate::i18n::{tr, trf};
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, palette};
use crate::views::Cx;
use crate::widgets::{buttons, common};
use egui::{RichText, Ui, vec2};
use gengfi_model::settings::{EQ_BANDS_HZ, EQ_MAX_DB, EQ_PRESETS, MAX_CROSSFADE_SECS};
use gengfi_model::{AutoplayMode, BlockTarget, Blocklist, Command, PlaybackSettings};

/// Playback cards state (drafts while dragging, the blocklist listing).
#[derive(Debug, Default)]
pub struct PlaybackCards {
    /// Crossfade being dragged (sent on release).
    crossfade_draft: Option<f32>,
    /// Custom bands being dragged (sent on release).
    bands_draft: Option<[f32; 10]>,
    preamp_draft: Option<f32>,
    blocklist: Loadable<Blocklist>,
}

/// Short label of a band centre frequency.
pub fn band_label(hz: f32) -> String {
    if hz >= 1000.0 { format!("{}k", (hz / 1000.0).round() as u32) } else { format!("{}", hz.round() as u32) }
}

impl PlaybackCards {
    /// Forces a blocklist reload the next time the page is shown.
    pub fn invalidate_blocklist(&mut self) {
        self.blocklist = Loadable::Idle;
    }

    pub fn apply_blocklist(&mut self, result: gengfi_model::Result<Blocklist>) {
        self.blocklist = match result {
            Ok(b) => Loadable::Ready(b),
            Err(e) => Loadable::Failed(e.message),
        };
    }

    fn ensure_blocklist(&mut self, net: &Net) {
        if matches!(self.blocklist, Loadable::Idle) {
            self.blocklist = Loadable::Loading;
            net.fetch(|c| Msg::Blocklist(c.blocklist()));
        }
    }

    /// The Playback card (crossfade, normalization...).
    pub fn show_playback(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let settings = cx.player.snapshot.settings.clone();
        self.playback_card(ui, cx, &settings);
    }

    /// The Equalizer card, followed by the Autoplay and Blocked cards.
    pub fn show_equalizer_and_more(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let settings = cx.player.snapshot.settings.clone();
        self.equalizer_card(ui, cx, &settings);
        ui.add_space(theme::GAP);
        autoplay_card(ui, cx, &settings);
        ui.add_space(theme::GAP);
        self.blocklist_card(ui, cx);
    }

    fn playback_card(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, s: &PlaybackSettings) {
        common::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            common::card_title(ui, tr("Playback"));
            ui.add_space(10.0);
            egui::Grid::new("playback").num_columns(2).spacing(vec2(24.0, 14.0)).show(ui, |ui| {
                label(ui, tr("Crossfade"));
                ui.horizontal(|ui| {
                    let mut v = self.crossfade_draft.unwrap_or(s.crossfade_secs);
                    let r = ui.add(
                        egui::Slider::new(&mut v, 0.0..=MAX_CROSSFADE_SECS)
                            .step_by(0.5)
                            .custom_formatter(|v, _| if v <= 0.0 { tr("Off").into() } else { format!("{v:.1} s") }),
                    );
                    if r.changed() {
                        self.crossfade_draft = Some(v);
                    }
                    if (r.drag_stopped() || (r.changed() && !r.dragged()))
                        && let Some(v) = self.crossfade_draft.take()
                    {
                        send(cx, PlaybackSettings { crossfade_secs: v, ..s.clone() });
                    }
                    hint(ui, tr("Blends the end of a track into the next one"));
                });
                ui.end_row();

                toggle_row(
                    ui,
                    cx,
                    s,
                    tr("Gapless"),
                    tr("No silence between tracks of an album or mix"),
                    s.gapless,
                    |s, v| s.gapless = v,
                );
                toggle_row(
                    ui,
                    cx,
                    s,
                    tr("Normalize volume"),
                    tr("Turns down tracks that are much louder than others"),
                    s.normalize,
                    |s, v| s.normalize = v,
                );
                toggle_row(
                    ui,
                    cx,
                    s,
                    tr("Skip non-music"),
                    tr("Skips intros, outros and skits in music videos (community SponsorBlock data)"),
                    s.skip_non_music,
                    |s, v| s.skip_non_music = v,
                );
                toggle_row(
                    ui,
                    cx,
                    s,
                    tr("Spread artists"),
                    tr("Shuffle avoids the same artist twice in a row"),
                    s.spread_artists,
                    |s, v| s.spread_artists = v,
                );
                toggle_row(
                    ui,
                    cx,
                    s,
                    tr("Prefer Opus"),
                    tr("YouTube's Opus streams sound better than AAC at the same size"),
                    s.prefer_opus,
                    |s, v| s.prefer_opus = v,
                );
                toggle_row(
                    ui,
                    cx,
                    s,
                    tr("Synced lyrics"),
                    tr("Looks up time-synced lyrics on LRCLIB (sends the song's title and artist to lrclib.net)"),
                    s.synced_lyrics,
                    |s, v| s.synced_lyrics = v,
                );
            });
        });
    }

    fn equalizer_card(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, s: &PlaybackSettings) {
        let eq = &s.equalizer;
        common::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                common::card_title(ui, tr("Equalizer"));
                ui.add_space(12.0);
                if buttons::switch(ui, eq.enabled, tr("Equalizer")).clicked() {
                    let mut n = s.clone();
                    n.equalizer.enabled = !eq.enabled;
                    send(cx, n);
                }
            });
            if let Some(over) = cx.player.snapshot.eq_override.as_deref() {
                let name = gengfi_model::settings::eq_preset(over).map_or(over, |p| tr(p.label));
                ui.label(
                    RichText::new(trf(
                        "{name} is active while a game runs (Game companion); your settings return after.",
                        &[("name", name)],
                    ))
                    .font(theme::regular(theme::size::CAPTION))
                    .color(palette::accent()),
                );
            }
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                for p in EQ_PRESETS {
                    if buttons::chip(ui, tr(p.label), eq.preset == p.id).on_hover_text(tr(p.hint)).clicked()
                        && eq.preset != p.id
                    {
                        let mut n = s.clone();
                        n.equalizer.preset = p.id.into();
                        n.equalizer.enabled = true;
                        send(cx, n);
                    }
                }
                if buttons::chip(ui, tr("Custom"), eq.preset == "custom").clicked() && eq.preset != "custom" {
                    let mut n = s.clone();
                    n.equalizer.bands_db = eq.effective_bands();
                    n.equalizer.preset = "custom".into();
                    n.equalizer.enabled = true;
                    send(cx, n);
                }
            });
            ui.add_space(10.0);
            let shown = self.bands_draft.unwrap_or_else(|| eq.effective_bands());
            let mut bands = shown;
            let mut released = false;
            ui.add_enabled_ui(eq.enabled, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().slider_width = 110.0;
                    for (i, hz) in EQ_BANDS_HZ.iter().enumerate() {
                        ui.vertical(|ui| {
                            ui.set_width(38.0);
                            let r = ui.add(
                                egui::Slider::new(&mut bands[i], -EQ_MAX_DB..=EQ_MAX_DB)
                                    .vertical()
                                    .step_by(0.5)
                                    .show_value(false),
                            );
                            let r = r.on_hover_text(trf(
                                "{hz} Hz: {i} dB",
                                &[("hz", &(band_label(*hz)).to_string()), ("i", &format!("{:+.1}", bands[i]))],
                            ));
                            released |= r.drag_stopped() || (r.changed() && !r.dragged());
                            ui.label(
                                RichText::new(band_label(*hz))
                                    .font(theme::regular(theme::size::CAPTION))
                                    .color(palette::text_faint()),
                            );
                        });
                    }
                    ui.add_space(14.0);
                    ui.vertical(|ui| {
                        let mut pre = self.preamp_draft.unwrap_or(eq.preamp_db);
                        let r = ui.add(
                            egui::Slider::new(&mut pre, -EQ_MAX_DB..=EQ_MAX_DB)
                                .vertical()
                                .step_by(0.5)
                                .show_value(false),
                        );
                        let r = r.on_hover_text(trf(
                            "Preamp: {pre} dB (lower it if boosts distort)",
                            &[("pre", &format!("{:+.1}", pre))],
                        ));
                        if r.changed() {
                            self.preamp_draft = Some(pre);
                        }
                        if (r.drag_stopped() || (r.changed() && !r.dragged()))
                            && let Some(p) = self.preamp_draft.take()
                        {
                            let mut n = s.clone();
                            n.equalizer.preamp_db = p;
                            send(cx, n);
                        }
                        ui.label(
                            RichText::new(tr("Pre"))
                                .font(theme::regular(theme::size::CAPTION))
                                .color(palette::text_faint()),
                        );
                    });
                });
            });
            if bands != shown {
                self.bands_draft = Some(bands);
            }
            if released && let Some(b) = self.bands_draft.take() {
                let mut n = s.clone();
                n.equalizer.bands_db = b;
                n.equalizer.preset = "custom".into();
                n.equalizer.enabled = true;
                send(cx, n);
            }
        });
    }

    fn blocklist_card(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        self.ensure_blocklist(cx.net);
        common::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            common::card_title(ui, tr("Blocked"));
            ui.add_space(6.0);
            match &self.blocklist {
                Loadable::Ready(b) if b.is_empty() => {
                    hint(ui, tr("Nothing is blocked. Right-click a track and choose \"Don't play this track\" or \"Don't play <artist>\"."));
                }
                Loadable::Ready(b) => {
                    let b = b.clone();
                    hint(ui, tr("Blocked artists and tracks never come up in radio, autoplay or collections."));
                    ui.add_space(6.0);
                    for a in &b.artists {
                        blocked_row(ui, cx, tr("Artist"), &a.name, BlockTarget::Artist { id: a.id.clone(), name: a.name.clone() });
                    }
                    for t in &b.tracks {
                        let text = if t.artist.is_empty() { t.title.clone() } else { format!("{} — {}", t.title, t.artist) };
                        let target =
                            BlockTarget::Track { video_id: t.video_id.clone(), title: t.title.clone(), artist: t.artist.clone() };
                        blocked_row(ui, cx, tr("Track"), &text, target);
                    }
                }
                Loadable::Failed(e) => {
                    ui.label(RichText::new(e).color(palette::danger()));
                }
                _ => common::loading(ui, tr("Loading")),
            }
        });
    }
}

fn label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(palette::text_dim()));
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()));
}

fn send(cx: &mut Cx<'_>, settings: PlaybackSettings) {
    cx.command(Command::SetPlaybackSettings { settings });
}

fn toggle_row(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    s: &PlaybackSettings,
    title: &str,
    help: &str,
    on: bool,
    set: impl FnOnce(&mut PlaybackSettings, bool),
) {
    label(ui, title);
    ui.horizontal(|ui| {
        if buttons::switch(ui, on, title).clicked() {
            let mut n = s.clone();
            set(&mut n, !on);
            send(cx, n);
        }
        ui.add_space(6.0);
        hint(ui, help);
    });
    ui.end_row();
}

fn autoplay_card(ui: &mut Ui, cx: &mut Cx<'_>, s: &PlaybackSettings) {
    common::card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        common::card_title(ui, tr("Autoplay"));
        ui.add_space(6.0);
        hint(ui, tr("What plays when the queue runs out (turn autoplay on in the queue panel)."));
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            for mode in AutoplayMode::ALL {
                let tip = match mode {
                    AutoplayMode::Balanced => tr("YouTube Music's usual mix"),
                    AutoplayMode::Familiar => tr("Artists you play often first (from your listening stats)"),
                    AutoplayMode::Discover => tr("Artists you have not heard yet"),
                    AutoplayMode::Popular => tr("The hits of similar artists"),
                    AutoplayMode::DeepCuts => tr("Lesser-known songs"),
                };
                if buttons::chip(ui, tr(mode.label()), s.autoplay.mode == mode).on_hover_text(tip).clicked()
                    && s.autoplay.mode != mode
                {
                    let mut n = s.clone();
                    n.autoplay.mode = mode;
                    send(cx, n);
                }
            }
        });
        ui.add_space(4.0);
        hint(ui, autoplay_mode_help(s.autoplay.mode));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if buttons::switch(ui, s.autoplay.songs_only, tr("Songs only")).clicked() {
                let mut n = s.clone();
                n.autoplay.songs_only = !s.autoplay.songs_only;
                send(cx, n);
            }
            ui.add_space(6.0);
            label(ui, tr("Songs only"));
            hint(ui, tr("Skip music videos in recommendations"));
        });
    });
}

fn blocked_row(ui: &mut Ui, cx: &mut Cx<'_>, kind: &str, text: &str, target: BlockTarget) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(kind).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint()));
        ui.add_space(4.0);
        ui.label(RichText::new(text).color(palette::text()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if buttons::pill_button(ui, None, tr("Unblock"), false).clicked() {
                cx.command(Command::Unblock { target });
            }
        });
    });
    common::hairline(ui);
}

/// What the selected autoplay mode does, under the chips.
fn autoplay_mode_help(mode: AutoplayMode) -> &'static str {
    match mode {
        AutoplayMode::Balanced => tr("YouTube Music's regular radio, seeded by the last song of the queue."),
        AutoplayMode::Familiar => tr(
            "The regular radio, with the artists you play most moved to the front and fewer new names. Based on your local listening stats of the past year.",
        ),
        AutoplayMode::Discover => tr("YouTube Music's Discover radio: mostly artists you have not heard yet."),
        AutoplayMode::Popular => tr("YouTube Music's Popular radio: the big songs around the last one you played."),
        AutoplayMode::DeepCuts => tr("YouTube Music's Deep cuts radio: lesser-known songs and B-sides."),
    }
}

#[cfg(test)]
mod tests {
    use super::band_label;

    #[test]
    fn band_labels() {
        assert_eq!(band_label(31.0), "31");
        assert_eq!(band_label(1000.0), "1k");
        assert_eq!(band_label(16000.0), "16k");
    }
}
