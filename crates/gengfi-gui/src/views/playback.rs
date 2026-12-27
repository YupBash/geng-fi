//! Settings → Playback: crossfade, gapless, normalization, non-music skipping,
//! shuffle spreading, the 10-band equalizer, autoplay tuning and the blocklist.

use crate::i18n::{tr, trf};
use crate::messages;
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, palette, space};
use crate::views::Cx;
use crate::widgets::form::Form;
use crate::widgets::{buttons, common};
use egui::{CornerRadius, RichText, Ui, vec2};
use gengfi_model::settings::{EQ_BANDS_HZ, EQ_MAX_DB, EQ_PRESETS, MAX_CROSSFADE_SECS};
use gengfi_model::{AutoplayMode, BlockTarget, Blocklist, Command, PlaybackSettings};
use std::time::{Duration, Instant};

/// While a band or the preamp is dragged, the curve is sent this often so
/// the change is heard during the drag, not only on release.
const LIVE_EQ_EVERY: Duration = Duration::from_millis(120);

/// Playback cards state (drafts while dragging, the blocklist listing).
#[derive(Debug, Default)]
pub struct PlaybackCards {
    /// Crossfade being dragged (sent on release).
    crossfade_draft: Option<f32>,
    /// Custom bands being dragged (sent on release, and every
    /// [`LIVE_EQ_EVERY`] meanwhile).
    bands_draft: Option<[f32; 10]>,
    preamp_draft: Option<f32>,
    /// Last equalizer send during a drag.
    eq_sent_at: Option<Instant>,
    blocklist: Loadable<Blocklist>,
}

/// Whether a dragged equalizer change can be sent now.
fn live_eq_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|t| now.duration_since(t) >= LIVE_EQ_EVERY)
}

/// `s` with custom band gains: moving a band leaves the preset for
/// "Custom" and turns the equalizer on.
fn with_custom_bands(s: &PlaybackSettings, bands: [f32; 10]) -> PlaybackSettings {
    let mut n = s.clone();
    n.equalizer.bands_db = bands;
    n.equalizer.preset = "custom".into();
    n.equalizer.enabled = true;
    n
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
        self.blocklist = Loadable::from_result(result);
    }

    fn ensure_blocklist(&mut self, net: &Net) {
        if matches!(self.blocklist, Loadable::Idle) {
            self.blocklist = Loadable::Loading;
            net.fetch(|c| Msg::Blocklist(c.blocklist()));
        }
    }

    /// The lines of "Playback": crossfade, normalization, autoplay, what is blocked.
    pub fn playback(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
        let s = &cx.player.snapshot.settings.clone();
        form.row(ui, tr("Crossfade"), tr("Blends the end of a track into the next one"), 190.0, |ui| {
            common::small_handles(ui);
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
        });
        let mut option = |ui: &mut Ui, title, help, on, set: fn(&mut PlaybackSettings, bool)| {
            option(ui, cx, form, s, [title, help], on, set);
        };
        let help = tr("No silence between tracks of an album or mix");
        option(ui, tr("Gapless"), help, s.gapless, |s, v| s.gapless = v);
        let help = tr("Evens out loud and quiet songs");
        option(ui, tr("Normalize volume"), help, s.normalize, |s, v| s.normalize = v);
        let help = tr("Skips intros, outros and skits in music videos (community SponsorBlock data)");
        option(ui, tr("Skip non-music"), help, s.skip_non_music, |s, v| s.skip_non_music = v);
        let help = tr("Shuffle avoids the same artist twice in a row");
        option(ui, tr("Spread artists"), help, s.spread_artists, |s, v| s.spread_artists = v);
        let help = tr("YouTube's Opus streams sound better than AAC at the same size");
        option(ui, tr("Prefer Opus"), help, s.prefer_opus, |s, v| s.prefer_opus = v);
        autoplay(ui, cx, form, s);
        self.blocked(ui, cx, form);
    }

    /// The lines of "Sound": the equalizer and the effects.
    pub fn sound(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
        let s = cx.player.snapshot.settings.clone();
        let on = s.equalizer.enabled;
        let help = tr("Shapes the sound with ten bands, or a ready-made curve.");
        option(ui, cx, form, &s, [tr("Equalizer"), help], on, |s, v| s.equalizer.enabled = v);
        form.block(ui, &[tr("Equalizer")], |ui| self.equalizer(ui, cx, &s));
        sound_effects(ui, cx, form, &s);
    }

    /// During a drag: whether to send the equalizer now; asks for a repaint
    /// to send it a bit later otherwise.
    fn live_eq_send(&mut self, ui: &Ui) -> bool {
        let now = Instant::now();
        if live_eq_due(self.eq_sent_at, now) {
            self.eq_sent_at = Some(now);
            true
        } else {
            ui.ctx().request_repaint_after(LIVE_EQ_EVERY);
            false
        }
    }

    /// The curves and the bands.
    fn equalizer(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, s: &PlaybackSettings) {
        let eq = &s.equalizer;
        ui.scope(|ui| {
            if let Some(over) = cx.player.snapshot.eq_override.clone() {
                game_override_notice(ui, cx, &over);
                ui.add_space(space::S);
            }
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
            let mut dragging = false;
            ui.add_enabled_ui(eq.enabled, |ui| {
                ui.horizontal(|ui| {
                    common::small_handles(ui);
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
                            dragging |= r.dragged();
                            slider_name(ui, r.rect, &band_label(*hz));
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
                        let release = r.drag_stopped() || (r.changed() && !r.dragged());
                        if let Some(p) = self.preamp_draft
                            && (release || (r.dragged() && p != eq.preamp_db && self.live_eq_send(ui)))
                        {
                            if release {
                                self.preamp_draft = None;
                            }
                            let mut n = s.clone();
                            n.equalizer.preamp_db = p;
                            send(cx, n);
                        }
                        slider_name(ui, r.rect, tr("Pre"));
                    });
                });
            });
            if bands != shown {
                self.bands_draft = Some(bands);
            }
            if let Some(b) = self.bands_draft {
                let unsent = b != eq.effective_bands() || eq.preset != "custom";
                if released {
                    self.bands_draft = None;
                    send(cx, with_custom_bands(s, b));
                } else if dragging && unsent && self.live_eq_send(ui) {
                    send(cx, with_custom_bands(s, b));
                }
            }
        });
    }

    /// The blocked artists and songs.
    fn blocked(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
        self.ensure_blocklist(cx.net);
        form.block(ui, &[tr("Blocked")], |ui| {
            ui.label(RichText::new(tr("Blocked")).font(theme::strong(theme::size::LABEL)).color(palette::text()));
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
                    ui.label(RichText::new(messages::error(e)).color(palette::danger()));
                }
                _ => {
                    ui.label(RichText::new(tr("Loading…")).color(palette::text_dim()));
                }
            }
        });
    }
}

/// Game mode plays one of its presets instead of the user's equalizer: say
/// so, with a one-click way back to the user's own.
fn game_override_notice(ui: &mut Ui, cx: &mut Cx<'_>, preset: &str) {
    let name = gengfi_model::settings::eq_preset(preset).map_or(preset, |p| tr(p.label));
    let accent = palette::accent();
    egui::Frame::new()
        .fill(accent.gamma_multiply(0.12))
        .stroke(egui::Stroke::new(1.0, accent.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(theme::radius_art()))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(trf("Game mode is using {name} instead of your equalizer.", &[("name", name)]))
                    .font(theme::strong(theme::size::BODY))
                    .color(palette::text()),
            );
            ui.add_space(2.0);
            hint(ui, tr("Any change to your equalizer below also brings it back."));
            ui.add_space(8.0);
            let button = buttons::pill_button(ui, None, tr("Use my equalizer in game"), true)
                .on_hover_text(tr("Games will keep your equalizer from now on (Game companion setting)."));
            if button.clicked() {
                cx.command(Command::SetEqOverride { preset: None });
                cx.net.fetch(|c| Msg::Companion {
                    saved: true,
                    result: crate::views::extensions::keep_my_equalizer_in_game(c),
                });
            }
        });
}

fn hint(ui: &mut Ui, text: &str) {
    let text = RichText::new(text).font(theme::regular(theme::size::SECONDARY)).color(palette::text_dim());
    ui.add(egui::Label::new(text).wrap());
}

fn send(cx: &mut Cx<'_>, settings: PlaybackSettings) {
    cx.command(Command::SetPlaybackSettings { settings });
}

/// An on/off line changing one of the player's settings.
fn option(
    ui: &mut Ui,
    cx: &mut Cx<'_>,
    form: &mut Form,
    s: &PlaybackSettings,
    [title, help]: [&str; 2],
    on: bool,
    set: fn(&mut PlaybackSettings, bool),
) {
    if form.switch(ui, title, help, on) {
        let mut n = s.clone();
        set(&mut n, !on);
        send(cx, n);
    }
}

fn autoplay(ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form, s: &PlaybackSettings) {
    if form.switch(ui, tr("Autoplay"), tr("Similar songs go on when the queue runs out."), cx.player.snapshot.autoplay)
    {
        cx.command(Command::SetAutoplay { enabled: !cx.player.snapshot.autoplay });
    }
    let modes = AutoplayMode::ALL.map(|mode| (mode, tr(mode.label())));
    if let Some(mode) =
        form.choice(ui, tr("What autoplay picks"), autoplay_mode_help(s.autoplay.mode), &modes, Some(s.autoplay.mode))
    {
        let mut n = s.clone();
        n.autoplay.mode = mode;
        send(cx, n);
    }
    let help = tr("Skip music videos in recommendations");
    option(ui, cx, form, s, [tr("Songs only"), help], s.autoplay.songs_only, |s, v| s.autoplay.songs_only = v);
}

/// Whether synced lyrics are looked up.
pub fn synced_lyrics(ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form) {
    let s = &cx.player.snapshot.settings.clone();
    let help = tr("Looks up time-synced lyrics on LRCLIB (sends the song's title and artist to lrclib.net)");
    option(ui, cx, form, s, [tr("Synced lyrics"), help], s.synced_lyrics, |s, v| s.synced_lyrics = v);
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

/// The name of a slider of the equalizer, centered under it.
fn slider_name(ui: &mut Ui, slider: egui::Rect, name: &str) {
    let name = RichText::new(name).font(theme::regular(theme::size::CAPTION)).color(palette::text_faint());
    ui.allocate_ui_with_layout(vec2(slider.width(), 0.0), egui::Layout::top_down(egui::Align::Center), |ui| {
        ui.set_width(slider.width());
        ui.label(name);
    });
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

pub(crate) fn sound_label(e: gengfi_model::settings::SoundEffect) -> &'static str {
    use gengfi_model::settings::SoundEffect as S;
    match e {
        S::None => tr("None"),
        S::SlowedReverb => tr("Slowed + Reverb"),
        S::Nightcore => tr("Nightcore"),
        S::BassBoost => tr("Bass Boosted"),
        S::EightD => tr("8D audio"),
        S::Underwater => tr("Underwater"),
        S::LoFi => tr("Lo-fi"),
        S::Telephone => tr("Telephone"),
    }
}

/// Slowed + reverb, nightcore or bass boost, on top of the equalizer.
fn sound_effects(ui: &mut Ui, cx: &mut Cx<'_>, form: &mut Form, s: &PlaybackSettings) {
    let effects = gengfi_model::settings::SoundEffect::ALL.map(|e| (e, sound_label(e)));
    let help = tr(
        "On everything you play, in game too. Slowed and Nightcore change the speed and the pitch; 8D turns the song around your head (with headphones).",
    );
    // In a friend's room, the speed is the host's.
    let refused = |e| cx.managed.as_ref().filter(|_| !s.sound.guest_may_pick(e)).map(crate::views::Managed::label);
    if let Some(sound) = form.choice_among(ui, tr("Sound effects"), help, &effects, Some(s.sound), refused) {
        send(cx, PlaybackSettings { sound, ..s.clone() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_of_the_bands_are_under_their_slider() {
        let mut page = PlaybackCards::default();
        let mut stage = crate::testing::Stage::new(vec2(1_000.0, 1_200.0));
        stage.frame(vec![], &mut |ui, cx| page.sound(ui, cx, &mut Form::new("")));
        for name in ["31", "1k", "16k"] {
            let slider = stage.find(&format!("{name} Hz: +0.0 dB")).rect.center().x;
            let text = stage.place(name).center().x;
            assert!((slider - text).abs() <= 1.0, "{name}: slider at {slider}, name at {text}");
        }
    }

    #[test]
    fn a_guest_picks_any_effect_that_keeps_the_speed() {
        let mut page = PlaybackCards::default();
        let mut stage = crate::testing::Stage::new(vec2(1_000.0, 1_200.0));
        stage.managed = Some(crate::views::Managed { name: "Ben".into(), paused_here: false });
        for (name, allowed) in [("Nightcore", false), ("Slowed + Reverb", false), ("Bass Boosted", true)] {
            stage.intents.clear();
            let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| page.sound(ui, cx, &mut Form::new(""));
            stage.frame(vec![], &mut draw);
            let at = stage.place(name).center();
            stage.click_at(at, &mut draw);
            assert_eq!(!stage.intents.is_empty(), allowed, "{name}");
        }
    }

    #[test]
    fn band_labels() {
        assert_eq!(band_label(31.0), "31");
        assert_eq!(band_label(1000.0), "1k");
        assert_eq!(band_label(16000.0), "16k");
    }

    #[test]
    fn moving_a_band_switches_to_custom() {
        let mut s = PlaybackSettings::default();
        s.equalizer.preset = "rock".into();
        s.equalizer.preamp_db = -2.0;
        let mut bands = s.equalizer.effective_bands();
        bands[3] = 4.5;
        let n = with_custom_bands(&s, bands);
        assert_eq!(n.equalizer.preset, "custom", "a preset chip would hide the edit");
        assert!(n.equalizer.enabled);
        assert_eq!(n.equalizer.effective_bands(), bands);
        assert_eq!(n.equalizer.preamp_db, -2.0);
        assert!(n.equalizer.is_active());
    }

    #[test]
    fn dragged_edits_are_sent_while_dragging() {
        let t = Instant::now();
        assert!(live_eq_due(None, t), "the first move is heard at once");
        assert!(!live_eq_due(Some(t), t + Duration::from_millis(30)));
        assert!(live_eq_due(Some(t), t + LIVE_EQ_EVERY));
    }
}
