//! Everything else, as on the computer: account, playback, sound and
//! equalizer, sleep timer, look, updates.

use super::field::{self, Field};
use super::{CHIPS, TOUCH, card, chip, header, section, toggle_row};
use crate::app::{DIM, Loadable, MobileApp, TEXT, accent};
use crate::i18n::tr;
use crate::platform;
use egui::{FontId, Rect, RichText, Sense, Ui, pos2, vec2};
use gengfi_model::settings::{AutoplayMode, EQ_BANDS_HZ, EQ_MAX_DB, EQ_PRESETS, SoundEffect};
use gengfi_model::{BlockTarget, Command};

pub fn show(ui: &mut Ui, app: &mut MobileApp) {
    header(ui, app, tr("More"), false);
    super::pages::update_card(ui, app);
    account(ui, app);
    section(ui, tr("Listen together"));
    ui.add_space(4.0);
    super::together::door(ui, app);
    if app.state.is_some() {
        playback(ui, app);
        sound(ui, app);
        section(ui, tr("Sleep timer"));
        ui.add_space(4.0);
        card(ui, |ui| sleep_timer(ui, app));
    }
    blocked(ui, app);
    super::scrobble::show(ui, app);
    personalization(ui, app);
    translation(ui, app);
    section(ui, tr("Search"));
    ui.add_space(4.0);
    card(ui, |ui| {
        let on = app.look.recent_searches;
        if toggle_row(ui, tr("Recent searches"), tr("Kept on this phone only"), on) {
            if on {
                app.searches.clear();
                app.save_searches();
            }
            let look = crate::look::Look { recent_searches: !on, ..app.look.clone() };
            let ctx = ui.ctx().clone();
            app.set_look(&ctx, look);
        }
    });
    section(ui, tr("Performance"));
    ui.add_space(4.0);
    card(ui, |ui| {
        let on = crate::perf::economy();
        let detail = if app.look.economy.is_none() {
            if crate::perf::small_phone() {
                tr("On by itself on this phone")
            } else {
                tr("Off by itself on this phone")
            }
        } else {
            tr("No spectrum, no animations, lighter covers")
        };
        if toggle_row(ui, tr("Economy mode"), detail, on) {
            let mut look = app.look.clone();
            look.economy = Some(!on);
            let ctx = ui.ctx().clone();
            app.set_look(&ctx, look);
        }
    });
    section(ui, tr("About"));
    ui.add_space(4.0);
    card(ui, |ui| {
        ui.label(RichText::new(format!("Geng-fi {}", env!("CARGO_PKG_VERSION"))).size(16.0));
        ui.label(RichText::new(tr("Free music player for YouTube Music.")).color(DIM).size(13.5));
        ui.add_space(6.0);
        if chip(ui, tr("Website"), false).clicked() {
            platform::open_url("https://github.com/YupBash/geng-fi");
        }
    });
}

/// The songs and artists never to play, and the way back.
fn blocked(ui: &mut Ui, app: &mut MobileApp) {
    /// Entries listed: far more than anyone scrolls through.
    const LISTED: usize = 100;
    app.want_blocked();
    if app.blocked.0 == 0 {
        return;
    }
    section(ui, tr("Blocked"));
    ui.add_space(4.0);
    card(ui, |ui| {
        let list = match app.blocked.1.clone() {
            Loadable::Ready(list) => list,
            Loadable::Failed(e) => {
                ui.label(RichText::new(crate::messages::error(&e)).color(DIM));
                return;
            }
            _ => {
                ui.spinner();
                return;
            }
        };
        let artists = list
            .artists
            .iter()
            .map(|a| (a.name.as_str(), tr("Artist"), BlockTarget::Artist { id: a.id.clone(), name: a.name.clone() }));
        let songs = list.tracks.iter().map(|t| {
            let target =
                BlockTarget::Track { video_id: t.video_id.clone(), title: t.title.clone(), artist: t.artist.clone() };
            (t.title.as_str(), t.artist.as_str(), target)
        });
        for (name, under, target) in artists.chain(songs).take(LISTED) {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if chip(ui, tr("Unblock"), false).clicked() {
                        app.command(Command::Unblock { target });
                    }
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), TOUCH), Sense::hover());
                    super::text_line(ui, rect.min + vec2(0.0, 4.0), name, 16.0, TEXT, rect.width());
                    super::text_line(ui, rect.min + vec2(0.0, 26.0), under, 13.0, DIM, rect.width());
                });
            });
        }
    });
}

fn account(ui: &mut Ui, app: &mut MobileApp) {
    section(ui, tr("Account"));
    ui.add_space(4.0);
    let signed = app.auth.as_ref().filter(|a| a.signed_in).map(|a| a.account.as_ref().map(|x| x.name.clone()));
    card(ui, |ui| match signed {
        Some(name) => {
            ui.label(RichText::new(format!("{} {}", tr("Signed in as"), name.unwrap_or_default())).size(16.0));
            ui.add_space(6.0);
            if chip(ui, tr("Sign out"), false).clicked() {
                app.sign_out();
            }
        }
        None => {
            ui.label(RichText::new(tr("Sign in to YouTube Music to see your playlists and liked songs.")).color(DIM));
            ui.add_space(6.0);
            let label = if app.signing_in { tr("Signing in…") } else { tr("Sign in") };
            if chip(ui, label, true).clicked() {
                app.sign_in();
            }
        }
    });
}

fn playback(ui: &mut Ui, app: &mut MobileApp) {
    let Some(state) = app.state.clone() else { return };
    let s = &state.settings;
    section(ui, tr("Playback"));
    ui.add_space(4.0);
    card(ui, |ui| {
        if toggle_row(ui, tr("Autoplay"), tr("Similar songs once the queue ends"), state.autoplay) {
            app.command(Command::SetAutoplay { enabled: !state.autoplay });
        }
        if state.autoplay {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = CHIPS;
                for (mode, label) in [
                    (AutoplayMode::Balanced, tr("Balanced")),
                    (AutoplayMode::Familiar, tr("Familiar")),
                    (AutoplayMode::Discover, tr("Discover")),
                    (AutoplayMode::Popular, tr("Popular")),
                    (AutoplayMode::DeepCuts, tr("Deep cuts")),
                ] {
                    if chip(ui, label, s.autoplay.mode == mode).clicked() {
                        app.set_settings(|x| x.autoplay.mode = mode);
                    }
                }
            });
            ui.add_space(6.0);
            if toggle_row(ui, tr("Songs only"), tr("No music videos in autoplay"), s.autoplay.songs_only) {
                app.set_settings(|x| x.autoplay.songs_only = !x.autoplay.songs_only);
            }
        }
        ui.separator();
        ui.label(RichText::new(tr("Crossfade")).size(16.0));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = CHIPS;
            for secs in [0.0f32, 2.0, 4.0, 6.0, 9.0, 12.0] {
                let label = if secs == 0.0 { tr("Off").to_owned() } else { format!("{secs} s") };
                if chip(ui, &label, (s.crossfade_secs - secs).abs() < 0.5).clicked() {
                    app.set_settings(|x| x.crossfade_secs = secs);
                }
            }
        });
        ui.separator();
        if toggle_row(ui, tr("Gapless"), tr("No silence between songs of an album"), s.gapless) {
            app.set_settings(|x| x.gapless = !x.gapless);
        }
        if toggle_row(ui, tr("Same volume for every song"), tr("Evens out loud and quiet songs"), s.normalize) {
            app.set_settings(|x| x.normalize = !x.normalize);
        }
        if toggle_row(ui, tr("Skip non-music"), tr("Skips intros and talk in music videos"), s.skip_non_music) {
            app.set_settings(|x| x.skip_non_music = !x.skip_non_music);
        }
        if toggle_row(ui, tr("Spread artists out"), tr("Avoids the same artist twice in a row"), s.spread_artists) {
            app.set_settings(|x| x.spread_artists = !x.spread_artists);
        }
    });
}

/// The sound mode (nightcore…) and the equalizer.
pub fn sound(ui: &mut Ui, app: &mut MobileApp) {
    section(ui, tr("Sound"));
    ui.add_space(4.0);
    card(ui, |ui| {
        sound_modes(ui, app);
        ui.separator();
        equalizer(ui, app);
    });
}

pub fn sound_modes(ui: &mut Ui, app: &mut MobileApp) {
    let current = app.state.as_ref().map(|s| s.settings.sound).unwrap_or_default();
    ui.label(RichText::new(tr("Sound mode")).size(16.0));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = CHIPS;
        for e in SoundEffect::ALL {
            let label = match e {
                SoundEffect::None => tr("Normal"),
                SoundEffect::SlowedReverb => tr("Slowed + Reverb"),
                SoundEffect::Nightcore => tr("Nightcore"),
                SoundEffect::BassBoost => tr("Bass Boosted"),
                SoundEffect::EightD => tr("8D audio"),
                SoundEffect::Underwater => tr("Underwater"),
                SoundEffect::LoFi => tr("Lo-fi"),
                SoundEffect::Telephone => tr("Telephone"),
            };
            if chip(ui, label, current == e).clicked() {
                app.set_settings(|x| x.sound = e);
            }
        }
    });
}

pub fn equalizer(ui: &mut Ui, app: &mut MobileApp) {
    let Some(eq) = app.state.as_ref().map(|s| s.settings.equalizer.clone()) else { return };
    if toggle_row(ui, tr("Equalizer"), "", eq.enabled) {
        app.set_settings(|x| x.equalizer.enabled = !x.equalizer.enabled);
    }
    if !eq.enabled {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = CHIPS;
        for p in EQ_PRESETS {
            let label = match p.id {
                "flat" => tr("Flat"),
                "competitive" => tr("Competitive"),
                "bass_boost" => tr("Bass boost"),
                "treble_boost" => tr("Treble boost"),
                "vocal" => tr("Vocal"),
                "electronic" => tr("Electronic"),
                _ => p.label,
            };
            if chip(ui, label, eq.preset == p.id).clicked() {
                app.set_settings(|x| {
                    x.equalizer.preset = p.id.to_owned();
                    x.equalizer.bands_db = p.bands_db;
                });
            }
        }
    });
    ui.add_space(8.0);
    // Ten bands: drag each up or down.
    let bands = eq.effective_bands();
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 170.0), Sense::hover());
    let chart = Rect::from_min_max(rect.min + vec2(0.0, 8.0), pos2(rect.max.x, rect.max.y - 26.0));
    let step = chart.width() / 10.0;
    let zero = chart.center().y;
    ui.painter().line_segment(
        [pos2(chart.min.x, zero), pos2(chart.max.x, zero)],
        egui::Stroke::new(1.0, egui::Color32::from_white_alpha(25)),
    );
    let drag_id = ui.make_persistent_id("eq-drag");
    let mut dragging: Option<(usize, f32)> = ui.data(|d| d.get_temp(drag_id));
    for (i, hz) in EQ_BANDS_HZ.iter().enumerate() {
        let x = chart.min.x + step * (i as f32 + 0.5);
        let col = Rect::from_center_size(pos2(x, chart.center().y), vec2(step, chart.height() + 16.0));
        let r = ui.interact(col, drag_id.with(i), Sense::drag());
        let db_at = |y: f32| ((zero - y) / (chart.height() / 2.0) * EQ_MAX_DB).clamp(-EQ_MAX_DB, EQ_MAX_DB).round();
        if let Some(p) = r.interact_pointer_pos()
            && r.dragged()
        {
            dragging = Some((i, db_at(p.y)));
        }
        let db = match dragging {
            Some((j, v)) if j == i => v,
            _ => bands[i],
        };
        if r.drag_stopped()
            && let Some((j, v)) = dragging.take()
            && j == i
        {
            app.set_settings(|x| {
                let mut b = x.equalizer.effective_bands();
                b[i] = v;
                x.equalizer.bands_db = b;
                x.equalizer.preset = "custom".into();
            });
        }
        ui.painter().line_segment(
            [pos2(x, chart.min.y), pos2(x, chart.max.y)],
            egui::Stroke::new(4.0, egui::Color32::from_white_alpha(18)),
        );
        let y = zero - db / EQ_MAX_DB * chart.height() / 2.0;
        ui.painter().line_segment([pos2(x, zero), pos2(x, y)], egui::Stroke::new(4.0, accent()));
        ui.painter().circle_filled(pos2(x, y), 8.0, TEXT);
        let label = if *hz >= 1000.0 { format!("{}k", hz / 1000.0) } else { format!("{hz}") };
        ui.painter().text(
            pos2(x, rect.max.y - 10.0),
            egui::Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.0),
            DIM,
        );
    }
    ui.data_mut(|d| match dragging {
        Some(v) => {
            d.insert_temp(drag_id, v);
        }
        None => {
            d.remove::<(usize, f32)>(drag_id);
        }
    });
}

/// Stop the music after a while, or at the end of the song.
pub fn sleep_timer(ui: &mut Ui, app: &mut MobileApp) {
    let timer = app.state.as_ref().and_then(|s| s.sleep_timer);
    match &timer {
        Some(t) if t.end_of_track => {
            ui.label(RichText::new(tr("Stops at the end of this song")).color(accent()));
        }
        Some(t) => {
            if let Some(end) = t.ends_at_ms {
                let left = end.saturating_sub(gengfi_model::time::now_ms()) / 60_000 + 1;
                ui.label(RichText::new(format!("{} {left} min", tr("Stops in"))).color(accent()));
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(10));
            }
        }
        None => {
            ui.label(RichText::new(tr("Pause the music after a while.")).color(DIM));
        }
    }
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = CHIPS;
        if chip(ui, tr("Off"), timer.is_none()).clicked() {
            app.command(Command::SetSleepTimer { minutes: None, end_of_track: false });
        }
        for m in [15u32, 30, 45, 60, 90] {
            if chip(ui, &format!("{m} min"), false).clicked() {
                app.command(Command::SetSleepTimer { minutes: Some(m), end_of_track: false });
                app.toast(format!("{} {m} min", tr("Stops in")));
            }
        }
        if chip(ui, tr("End of song"), timer.as_ref().is_some_and(|t| t.end_of_track)).clicked() {
            app.command(Command::SetSleepTimer { minutes: None, end_of_track: true });
        }
    });
}

/// Accent color, background, cover style, companion, text size.
/// Where a free DeepL key is made.
const DEEPL_SIGN_UP: &str = "https://www.deepl.com/pro-api";

/// A DeepL key or an e-mail address, when the free translations run out.
fn translation(ui: &mut Ui, app: &mut MobileApp) {
    if app.state.is_none() {
        return;
    }
    app.want_translation_settings();
    section(ui, tr("Lyrics translation"));
    ui.add_space(4.0);
    card(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 8.0);
        ui.label(
            RichText::new(tr("Free and without an account, MyMemory translates a few songs a day. For many more, add a free DeepL key (500,000 characters a month) or your e-mail address (10 times more on MyMemory). A song already translated never counts again."))
                .color(DIM)
                .size(13.5),
        );
        let current = match app.tr_settings.clone() {
            Loadable::Ready(s) => s,
            Loadable::Failed(e) => {
                ui.label(RichText::new(crate::messages::error(&e)).color(DIM));
                return;
            }
            _ => return,
        };
        ui.label(RichText::new(tr("DeepL key")).size(15.0));
        let hint = if current.deepl_key.is_empty() { tr("Optional").to_owned() } else { current.deepl_key.clone() };
        let mut key = std::mem::take(&mut app.tr_key);
        field::boxed(ui, app, &mut key, Field { secret: true, ..Field::new("deepl-key", &hint) });
        app.tr_key = key;
        ui.label(RichText::new(tr("E-mail for MyMemory")).size(15.0));
        let mut email = std::mem::take(&mut app.tr_email);
        field::boxed(ui, app, &mut email, Field::new("my-memory-email", tr("Optional")));
        app.tr_email = email;
        ui.horizontal_wrapped(|ui| {
            let changed = !app.tr_key.trim().is_empty() || app.tr_email.trim() != current.email;
            if changed && chip(ui, tr("Save"), true).clicked() {
                let key = Some(app.tr_key.trim().to_owned()).filter(|k| !k.is_empty());
                let email = Some(app.tr_email.trim().to_owned()).filter(|e| *e != current.email);
                app.save_translation_settings(key, email);
            }
            if !current.deepl_key.is_empty() && chip(ui, tr("Remove the key"), false).clicked() {
                app.save_translation_settings(Some(String::new()), None);
            }
            if chip(ui, tr("Get a free DeepL key"), false).clicked() {
                crate::platform::open_url(DEEPL_SIGN_UP);
            }
        });
        if let Some((note, error)) = &app.tr_note {
            ui.label(RichText::new(note).color(if *error { egui::Color32::from_rgb(0xFF, 0x7A, 0x7A) } else { DIM }));
        }
    });
}

fn personalization(ui: &mut Ui, app: &mut MobileApp) {
    use crate::look::{ACCENTS, Buddy, Cover, SIZES, rgb};
    section(ui, tr("Personalization"));
    ui.add_space(4.0);
    let mut look = app.look.clone();
    let label = |ui: &mut Ui, text: &str| {
        ui.add_space(6.0);
        ui.label(RichText::new(text).color(DIM));
        ui.add_space(2.0);
    };
    card(ui, |ui| {
        ui.spacing_mut().item_spacing = CHIPS;
        label(ui, tr("Accent color"));
        ui.horizontal_wrapped(|ui| {
            for c in ACCENTS {
                let (rect, r) = ui.allocate_exact_size(vec2(TOUCH, TOUCH), Sense::click());
                ui.painter().circle_filled(rect.center(), 16.0, rgb(c));
                if look.accent == c {
                    ui.painter().circle_stroke(rect.center(), 19.5, egui::Stroke::new(2.5, TEXT));
                }
                if r.clicked() {
                    look.accent = c;
                }
            }
        });
        label(ui, tr("Background"));
        ui.horizontal_wrapped(|ui| {
            for (black, text) in [(false, tr("Dark")), (true, tr("Black"))] {
                if chip(ui, text, look.black == black).clicked() {
                    look.black = black;
                }
            }
        });
        label(ui, tr("Cover of the playing song"));
        ui.horizontal_wrapped(|ui| {
            for c in Cover::ALL {
                if chip(ui, c.label(), look.cover == c).clicked() {
                    look.cover = c;
                }
            }
        });
        label(ui, tr("Seek bar companion"));
        ui.horizontal_wrapped(|ui| {
            for b in Buddy::ALL {
                if chip(ui, b.label(), look.buddy == b).clicked() {
                    look.buddy = b;
                }
            }
        });
        label(ui, tr("Text size"));
        ui.horizontal_wrapped(|ui| {
            for s in SIZES {
                if chip(ui, &format!("{s} %"), look.text_size == s).clicked() {
                    look.text_size = s;
                }
            }
        });
        label(ui, tr("Lyrics"));
        ui.horizontal_wrapped(|ui| {
            for (i, name) in [tr("Small"), tr("Medium"), tr("Large"), tr("Huge")].into_iter().enumerate() {
                if chip(ui, name, usize::from(look.lyrics_size) == i).clicked() {
                    look.lyrics_size = i as u8;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if chip(ui, tr("Centered"), look.lyrics_center).clicked() {
                look.lyrics_center = !look.lyrics_center;
            }
            if chip(ui, tr("Translate"), look.lyrics_translate).clicked() {
                look.lyrics_translate = !look.lyrics_translate;
            }
        });
    });
    if look != app.look {
        let ctx = ui.ctx().clone();
        app.set_look(&ctx, look);
    }
}
