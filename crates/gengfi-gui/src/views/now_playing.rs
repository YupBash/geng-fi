//! Now Playing: big artwork, track details, stream info and (synced) lyrics.

use crate::format;
use crate::i18n::Lang;
use crate::i18n::{tr, trf};
use crate::messages;
use crate::nav::Route;
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, Icon, palette, space};
use crate::views::Cx;
use crate::widgets::{art, buttons, common};
use egui::{Align, Layout, RichText, Sense, Ui, vec2};
use gengfi_model::{
    LYRICS_OFFSET_MAX_MS, LyricLine, Lyrics, LyricsChoice, LyricsPick, LyricsVersion, LyricsVersions, Track, VideoId,
};

/// One step of the timing control (ms).
const OFFSET_STEP_MS: i32 = 500;
/// Height of the versions list in the "Wrong lyrics?" menu before it scrolls.
const VERSIONS_MAX_HEIGHT: f32 = 360.0;
/// The lyrics are beside the cover in a page wider than this.
const TWO_COLUMNS: f32 = 560.0;
/// The cover follows the window up to this size, about that of its picture.
const MAX_COVER: f32 = 600.0;
/// Longer lines would be hard to follow.
const LYRICS_MAX_WIDTH: f32 = 860.0;
/// What the page leaves above and below its content.
const PAGE_EDGES: f32 = 36.0;
/// The lyrics stay where the user scrolled them for this long.
const READING_MS: u64 = 4_000;

/// Now Playing page state (lyrics of the current track).
#[derive(Debug, Default)]
pub struct NowPlayingPage {
    lyrics_for: Option<VideoId>,
    lyrics: Loadable<Option<Lyrics>>,
    last_line: Option<usize>,
    /// Width the lyrics were wrapped to.
    last_width: f32,
    /// The user scrolls the lyrics: they follow the music again after this (ms).
    reading_until: u64,
    /// The versions of the song ("Wrong lyrics?"), fetched when the menu opens.
    versions: Loadable<LyricsVersions>,
    /// The user's choice for the song, once known.
    choice: Option<LyricsChoice>,
    /// A choice is being saved.
    saving: bool,
    /// The lyrics in the interface's language, and that language.
    translation: Loadable<gengfi_model::LyricsTranslation>,
    translation_lang: Option<String>,
}

/// `choice` with its timing moved by `delta_ms`, within the allowed range.
pub fn shifted(choice: LyricsChoice, delta_ms: i32) -> LyricsChoice {
    let offset_ms = (choice.offset_ms + delta_ms).clamp(-LYRICS_OFFSET_MAX_MS, LYRICS_OFFSET_MAX_MS);
    LyricsChoice { offset_ms, ..choice }
}

/// A timing offset in seconds with its sign ("+1.5", "-0.5", "0"), with the
/// decimal separator of `lang`.
pub fn offset_text(offset_ms: i32, lang: Lang) -> String {
    let text = match offset_ms {
        0 => "0".to_owned(),
        ms if ms % 1000 == 0 => format!("{:+}", ms / 1000),
        ms => format!("{:+.1}", f64::from(ms) / 1000.0),
    };
    if lang == Lang::En { text } else { text.replace('.', ",") }
}

/// The two lines of a version in the menu: its name and what it offers.
fn version_lines(v: &LyricsVersion) -> (String, String) {
    let kind = if v.instrumental {
        tr("Instrumental")
    } else if v.synced {
        tr("Synced")
    } else {
        tr("Text only")
    };
    let mut meta = Vec::new();
    match v.version {
        LyricsPick::Ytm => meta.push("YouTube Music".to_owned()),
        LyricsPick::Netease(_) => {
            meta.push("NetEase".to_owned());
            if let Some(album) = v.album.as_deref().filter(|a| !a.is_empty()) {
                meta.push(album.to_owned());
            }
        }
        _ => {
            meta.push("LRCLIB".to_owned());
            if let Some(album) = v.album.as_deref().filter(|a| !a.is_empty()) {
                meta.push(album.to_owned());
            }
        }
    }
    if v.duration_ms.is_some() {
        meta.push(format::duration(v.duration_ms));
    }
    meta.push(kind.to_owned());
    let name = if v.artist.is_empty() { v.track.clone() } else { format!("{} – {}", v.track, v.artist) };
    (name, meta.join(" · "))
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
        self.versions = Loadable::Idle;
        self.choice = None;
        self.saving = false;
        self.clear_translation();
        let id = video.clone();
        net.fetch(move |c| {
            let result = c.lyrics(&id);
            Msg::Lyrics { video_id: id, result }
        });
    }

    pub fn apply(&mut self, video_id: &VideoId, result: gengfi_model::Result<Option<Lyrics>>) {
        if self.lyrics_for.as_ref() == Some(video_id) {
            self.lyrics = Loadable::from_result(result);
            self.clear_translation();
        }
    }

    fn clear_translation(&mut self) {
        self.translation = Loadable::Idle;
        self.translation_lang = None;
    }

    /// Asks for the translation of the lyrics shown, once per song and language.
    fn ensure_translation(&mut self, net: &Net, on: bool) {
        let lang = crate::i18n::current().code();
        if !on || !matches!(self.lyrics, Loadable::Ready(Some(_))) || self.translation_lang.as_deref() == Some(lang) {
            return;
        }
        let Some(id) = self.lyrics_for.clone() else { return };
        self.translation_lang = Some(lang.to_owned());
        self.translation = Loadable::Loading;
        net.fetch(move |c| {
            let result = c.lyrics_translation(&id, lang);
            Msg::LyricsTranslation { video_id: id, lang: lang.to_owned(), result }
        });
    }

    pub fn apply_translation(
        &mut self,
        video_id: &VideoId,
        lang: &str,
        result: gengfi_model::Result<gengfi_model::LyricsTranslation>,
    ) {
        if self.lyrics_for.as_ref() == Some(video_id) && self.translation_lang.as_deref() == Some(lang) {
            self.translation = Loadable::from_result(result);
        }
    }

    /// The translation of line `i`, when shown.
    fn translated(&self, on: bool, i: usize) -> Option<&str> {
        if !on {
            return None;
        }
        self.translation.ready()?.lines.get(i)?.as_deref()
    }

    pub fn apply_versions(&mut self, video_id: &VideoId, result: gengfi_model::Result<LyricsVersions>) {
        if self.lyrics_for.as_ref() != Some(video_id) {
            return;
        }
        if let Ok(list) = &result
            && !self.saving
        {
            self.choice = Some(list.choice);
        }
        self.versions = Loadable::from_result(result);
    }

    /// The answer to a saved choice; returns the error to show, if any.
    pub fn apply_choice(
        &mut self,
        video_id: &VideoId,
        result: gengfi_model::Result<(LyricsChoice, Option<Lyrics>)>,
    ) -> Option<String> {
        if self.lyrics_for.as_ref() != Some(video_id) {
            return None;
        }
        self.saving = false;
        match result {
            Ok((choice, lyrics)) => {
                self.choice = Some(choice);
                if let Some(list) = self.versions.ready_mut() {
                    list.choice = choice;
                }
                self.lyrics = Loadable::Ready(lyrics);
                self.last_line = None;
                self.clear_translation();
                None
            }
            Err(e) => Some(trf("Couldn't change the lyrics: {e}", &[("e", &messages::error(&e))])),
        }
    }

    fn load_versions(&mut self, net: &Net) {
        let Some(id) = self.lyrics_for.clone() else { return };
        if matches!(self.versions, Loadable::Loading) || self.versions.ready().is_some() {
            return;
        }
        self.versions = Loadable::Loading;
        net.fetch(move |c| {
            let result = c.lyrics_versions(&id);
            Msg::LyricsVersions { video_id: id, result }
        });
    }

    /// Saves `change` applied to the song's choice (asked first when not known
    /// yet), then reloads the lyrics.
    fn change_choice(&mut self, net: &Net, change: impl FnOnce(LyricsChoice) -> LyricsChoice + Send + 'static) {
        let Some(id) = self.lyrics_for.clone() else { return };
        if self.saving {
            return;
        }
        self.saving = true;
        let known = self.choice;
        net.fetch(move |c| {
            let result = (|| {
                let base = match known {
                    Some(choice) => choice,
                    None => c.lyrics_versions(&id)?.choice,
                };
                let choice = change(base);
                c.set_lyrics_choice(&id, choice)?;
                Ok((choice, c.lyrics(&id)?))
            })();
            Msg::LyricsChoice { video_id: id, result }
        });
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
        // The room on screen, whatever the page is scrolled to.
        let height = (ui.clip_rect().height() - PAGE_EDGES).max(240.0);
        let width = ui.available_width();
        let bare = match &self.lyrics {
            Loadable::Ready(Some(l)) => l.synced.is_empty() && l.text.trim().is_empty(),
            Loadable::Ready(None) | Loadable::Failed(_) => true,
            Loadable::Idle | Loadable::Loading => false,
        };
        ui.add_space(space::S);
        let height = height - space::S;
        if width < TWO_COLUMNS {
            // Little room: the song on one line, the lyrics under it.
            ui.horizontal(|ui| {
                cover(ui, cx, &track, 112.0);
                ui.add_space(space::S);
                ui.vertical(|ui| details(ui, cx, &track, theme::size::SECTION));
            });
            ui.add_space(space::L);
            self.lyrics_column(ui, cx, height - 112.0 - space::L);
        } else if bare {
            // No lyrics: the song takes the page.
            let side = (width * 0.48).min(height).min(MAX_COVER);
            ui.horizontal_top(|ui| {
                cover(ui, cx, &track, side);
                ui.add_space(space::XXL);
                // The text stands on the bottom edge of the cover.
                let id = ui.scope_id().with("bare-text");
                let last: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(160.0);
                ui.vertical(|ui| {
                    ui.add_space((side - last).max(0.0));
                    let top = ui.cursor().top();
                    details(ui, cx, &track, theme::size::HERO);
                    ui.add_space(space::XL);
                    self.lyrics_ui(ui, cx);
                    self.controls_ui(ui, cx);
                    let now = ui.min_rect().bottom() - top;
                    if (now - last).abs() > 0.5 {
                        ui.data_mut(|d| d.insert_temp(id, now));
                        ui.ctx().request_discard("the height of the text beside the cover");
                    }
                });
            });
        } else {
            let gap = if width > 1_000.0 { space::XXXL + space::L } else { space::XXL };
            let title_size = if width > 1_000.0 { theme::size::HERO } else { theme::size::PAGE_TITLE };
            let side = (width * 0.42).min(MAX_COVER);
            let text = details_height(ui, &track, title_size, side, cx.player.snapshot.stream.is_some());
            let side = side.min(height - text).max(200.0);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(side);
                    cover(ui, cx, &track, side);
                    ui.add_space(space::L);
                    details(ui, cx, &track, title_size);
                });
                ui.add_space(gap);
                ui.vertical(|ui| {
                    ui.set_max_width(LYRICS_MAX_WIDTH.min(ui.available_width()));
                    self.lyrics_column(ui, cx, height);
                });
            });
        }
    }

    /// The lyrics under their title and controls, `height` points in all.
    fn lyrics_column(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, height: f32) {
        let top = ui.cursor().top();
        ui.horizontal(|ui| {
            ui.label(theme::title(tr("Lyrics"), theme::size::SECTION));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| self.controls_ui(ui, cx));
        });
        ui.add_space(space::M);
        // The lyrics scroll on their own: following the sung line must not
        // scroll the page and hide the cover.
        let height = (height - (ui.cursor().top() - top)).max(160.0);
        // Read first: the lyrics take the wheel's movement.
        let moving = ui.input(|i| i.smooth_scroll_delta().y != 0.0 || i.pointer.primary_down());
        let shown = egui::ScrollArea::vertical()
            .id_salt("lyrics")
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| self.lyrics_ui(ui, cx));
        if moving && ui.rect_contains_pointer(shown.inner_rect) {
            self.reading_until = cx.now_ms + READING_MS;
        }
    }

    /// The "Wrong lyrics?" menu (another version, the timing), and the
    /// translation and Latin letters switches.
    fn controls_ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        if matches!(self.lyrics, Loadable::Idle | Loadable::Loading) {
            return;
        }
        let shown = match &self.lyrics {
            Loadable::Ready(Some(l)) => Some(l),
            _ => None,
        };
        let has_romaji = shown.is_some_and(|l| l.synced.iter().any(|line| line.romaji.is_some()));
        let has_text = shown.is_some();
        ui.add_enabled_ui(!self.saving, |ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            let wrong = buttons::text_link(
                ui,
                tr("Wrong lyrics?"),
                theme::regular(theme::size::SECONDARY),
                palette::text_dim(),
            );
            if wrong.clicked() {
                self.load_versions(cx.net);
            }
            egui::Popup::menu(&wrong).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                ui.set_min_width(300.0);
                ui.set_max_width(420.0);
                self.timing_ui(ui, cx);
                self.versions_menu(ui, cx);
            });
            if !has_text {
                return;
            }
            ui.add_space(space::XS);
            if has_romaji {
                let on = cx.prefs.lyrics_romaji;
                if buttons::chip(ui, "Romaji", on).on_hover_text(tr("Japanese also in Latin letters")).clicked() {
                    cx.emit(crate::views::Intent::SetLyricsRomaji(!on));
                }
            }
            let on = cx.prefs.lyrics_translate;
            let label = if on && matches!(self.translation, Loadable::Loading) {
                tr("Translating…")
            } else {
                tr("Translate")
            };
            let tip = tr("Also show the lyrics in the app's language (sent to MyMemory, or DeepL with your key)");
            if buttons::chip(ui, label, on).on_hover_text(tip).clicked() {
                cx.emit(crate::views::Intent::SetLyricsTranslate(!on));
            }
        });
    }

    /// Why the translation asked for isn't there.
    fn translation_note(&self, on: bool) -> Option<&'static str> {
        match &self.translation {
            _ if !on => None,
            Loadable::Ready(t) if t.same_language() => Some(tr("Already in your language")),
            Loadable::Failed(e) if e.message.contains("allowance") => {
                Some(tr("Free translations used up for today: add a DeepL key in Settings"))
            }
            Loadable::Failed(_) => Some(tr("Translation unavailable")),
            _ => None,
        }
    }

    /// Shows synced lyrics earlier or later.
    fn timing_ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let Loadable::Ready(Some(shown)) = &self.lyrics else { return };
        if shown.synced.is_empty() {
            return;
        }
        // The saved choice once known, otherwise the shift the lyrics carry.
        let offset = self.choice.map_or(shown.offset_ms, |c| c.offset_ms);
        let lang = crate::i18n::current();
        let step = |ms| trf("{n} s", &[("n", &offset_text(ms, lang))]);
        let mut delta = 0;
        ui.add_enabled_ui(!self.saving, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("Timing")).color(palette::text()));
                ui.add_space(space::S);
                if buttons::chip(ui, &step(-OFFSET_STEP_MS), false)
                    .on_hover_text(tr("Show the lyrics earlier"))
                    .clicked()
                {
                    delta = -OFFSET_STEP_MS;
                }
                let color = if offset == 0 { palette::text_faint() } else { palette::text() };
                ui.label(RichText::new(step(offset)).font(theme::regular(theme::size::SECONDARY)).color(color));
                if buttons::chip(ui, &step(OFFSET_STEP_MS), false).on_hover_text(tr("Show the lyrics later")).clicked()
                {
                    delta = OFFSET_STEP_MS;
                }
            });
        });
        ui.add_space(space::S);
        if delta != 0 {
            self.change_choice(cx.net, move |c| shifted(c, delta));
        }
    }

    fn versions_menu(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        ui.label(RichText::new(tr("Pick the lyrics for this song")).color(palette::text_dim()));
        ui.add_space(4.0);
        let list = match &self.versions {
            Loadable::Idle | Loadable::Loading => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(tr("Looking for versions…"));
                });
                return;
            }
            Loadable::Failed(e) => {
                ui.label(RichText::new(messages::error(e)).color(palette::danger()));
                return;
            }
            Loadable::Ready(list) => list,
        };
        let current = list.choice.version;
        let mut picked = None;
        if ui.selectable_label(current == LyricsPick::Auto, tr("Automatic")).clicked() {
            picked = Some(LyricsPick::Auto);
        }
        // Up to 31 versions: the list scrolls instead of leaving the window.
        egui::ScrollArea::vertical().max_height(VERSIONS_MAX_HEIGHT).show(ui, |ui| {
            for v in &list.versions {
                let (name, meta) = version_lines(v);
                let mut job = egui::text::LayoutJob::default();
                let style = ui.style();
                RichText::new(name).color(palette::text()).append_to(
                    &mut job,
                    style,
                    egui::FontSelection::Default,
                    Align::Min,
                );
                RichText::new(format!("\n{meta}"))
                    .font(theme::regular(theme::size::CAPTION))
                    .color(palette::text_faint())
                    .append_to(&mut job, style, egui::FontSelection::Default, Align::Min);
                if ui.selectable_label(current == v.version, job).clicked() {
                    picked = Some(v.version);
                }
            }
        });
        if list.versions.is_empty() {
            ui.label(RichText::new(tr("No other versions found.")).color(palette::text_faint()));
        }
        if ui.selectable_label(current == LyricsPick::Off, tr("No lyrics")).clicked() {
            picked = Some(LyricsPick::Off);
        }
        // Another version has its own timing: the offset starts again from zero.
        if let Some(version) = picked.filter(|p| *p != current) {
            self.change_choice(cx.net, move |_| LyricsChoice { version, offset_ms: 0 });
            ui.close();
        }
    }

    fn lyrics_ui(&mut self, ui: &mut Ui, cx: &mut Cx<'_>) {
        let translate = cx.prefs.lyrics_translate;
        self.ensure_translation(cx.net, translate);
        if cx.prefs.lyrics_center {
            ui.with_layout(egui::Layout::top_down(Align::Center), |ui| self.lyrics_lines(ui, cx, translate));
        } else {
            self.lyrics_lines(ui, cx, translate);
        }
    }

    fn lyrics_lines(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, translate: bool) {
        // Larger in the wide column of a large window, read from further away.
        let size = cx.prefs.lyrics_size.points() * if ui.available_width() > 700.0 { 1.2 } else { 1.0 };
        let line_h = (size * 1.35).round();
        let line_gap = (size * 0.5).round();
        if let Some(note) = self.translation_note(translate) {
            common::caption(ui, note);
            ui.add_space(space::S);
        }
        let halign = if cx.prefs.lyrics_center { Align::Center } else { Align::LEFT };
        let sub_font = theme::regular((size * 0.7).max(theme::size::SECONDARY));
        match &self.lyrics {
            Loadable::Idle | Loadable::Loading => common::loading(ui, tr("Looking for lyrics…")),
            Loadable::Failed(e) => {
                ui.label(
                    RichText::new(trf("Lyrics unavailable: {e}", &[("e", &messages::error(e))]))
                        .color(palette::text_dim()),
                );
            }
            Loadable::Ready(None) => {
                ui.label(RichText::new(tr("No lyrics for this track.")).color(palette::text_dim()));
            }
            Loadable::Ready(Some(lyrics)) if !lyrics.synced.is_empty() => {
                ui.spacing_mut().item_spacing.y = 0.0;
                let position = cx.player.position(cx.now_ms);
                let active = active_line(&lyrics.synced, position);
                // Another line, or lines wrapped anew: the one being sung is elsewhere.
                let width = ui.available_width().round();
                let changed = active != self.last_line || width != self.last_width;
                (self.last_line, self.last_width) = (active, width);
                let romaji = cx.prefs.lyrics_romaji;
                if active.is_some_and(|a| !lyrics.synced[a].words.is_empty()) {
                    // Word by word: keep the highlight moving smoothly.
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
                }
                for (i, line) in lyrics.synced.iter().enumerate() {
                    let (color, font) = match active {
                        Some(a) if a == i => (palette::text(), theme::strong(size)),
                        Some(a) if i < a => (palette::text_faint(), theme::regular(size)),
                        _ => (palette::text_dim(), theme::regular(size)),
                    };
                    let r = if active == Some(i) && !line.words.is_empty() {
                        // Karaoke: sung words lit, the one being sung filling up.
                        let mut job = karaoke_job(line, position, font, line_h, ui.available_width());
                        job.halign = halign;
                        ui.add(egui::Label::new(job).sense(Sense::click()))
                    } else {
                        let text = if line.text.trim().is_empty() { "♪" } else { line.text.as_str() };
                        let rich = RichText::new(text).font(font).color(color).line_height(Some(line_h));
                        ui.add(egui::Label::new(rich).wrap().sense(Sense::click()))
                    };
                    let sub = if active == Some(i) { palette::text_dim() } else { palette::text_faint() };
                    if romaji && let Some(latin) = line.romaji.as_deref() {
                        ui.add(egui::Label::new(RichText::new(latin).font(sub_font.clone()).color(sub)).wrap());
                    }
                    if let Some(t) = self.translated(translate, i) {
                        ui.add(egui::Label::new(RichText::new(t).font(sub_font.clone()).italics().color(sub)).wrap());
                    }
                    if changed && active == Some(i) && cx.now_ms >= self.reading_until {
                        r.scroll_to_me(Some(Align::Center));
                    }
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        cx.command(gengfi_model::Command::Seek { position_ms: line.start_ms });
                        self.reading_until = 0;
                    }
                    ui.add_space(line_gap);
                }
                source(ui, lyrics);
            }
            Loadable::Ready(Some(lyrics)) => {
                ui.spacing_mut().item_spacing = vec2(0.0, 4.0);
                let translated = translate && self.translation.ready().is_some_and(|t| !t.same_language());
                if translated {
                    for (i, text) in lyrics.text.lines().enumerate() {
                        let rich = RichText::new(text)
                            .font(theme::regular(size))
                            .color(palette::text())
                            .line_height(Some(line_h));
                        ui.add(egui::Label::new(rich).wrap());
                        if let Some(t) = self.translated(translate, i) {
                            let rich = RichText::new(t).font(sub_font.clone()).italics().color(palette::text_dim());
                            ui.add(egui::Label::new(rich).wrap());
                        }
                    }
                } else {
                    let rich = RichText::new(&lyrics.text)
                        .font(theme::regular(size))
                        .color(palette::text())
                        .line_height(Some(line_h));
                    ui.add(egui::Label::new(rich).wrap());
                }
                source(ui, lyrics);
            }
        }
    }
}

/// The line being sung, word by word: sung words lit, the current one
/// lighting up as it is sung, the rest dim.
fn karaoke_job(
    line: &LyricLine,
    position_ms: u64,
    font: egui::FontId,
    line_height: f32,
    width: f32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    for (word, progress) in line.word_progress(position_ms) {
        let color = crate::color::lerp(palette::text_faint(), palette::text(), progress);
        let line_height = Some(line_height);
        job.append(
            &word.text,
            0.0,
            egui::TextFormat { font_id: font.clone(), color, line_height, ..Default::default() },
        );
    }
    job
}

/// The playing song's cover, in the chosen style.
fn cover(ui: &mut Ui, cx: &mut Cx<'_>, track: &Track, side: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(side), Sense::hover());
    let rect = art::arriving(ui, rect, track);
    let playing = cx.player.is_playing() && cx.visible;
    art::paint_styled(ui, cx.art, rect, &track.thumbnails, cx.prefs.cover_style, playing, &track.title);
}

/// The title on two lines at most.
fn title_galley(ui: &Ui, track: &Track, size: f32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job =
        egui::text::LayoutJob::simple(track.title.clone(), theme::display(size), palette::text(), width.max(1.0));
    job.wrap.max_rows = 2;
    job.sections[0].format.line_height = Some((size * 1.12).round());
    ui.painter().layout_job(job)
}

/// Height of [`details`] under a cover of `width` points.
fn details_height(ui: &Ui, track: &Track, size: f32, width: f32, stream: bool) -> f32 {
    let line = |shown: bool| if shown { 24.0 } else { 0.0 };
    title_galley(ui, track, size, width).size().y + 60.0 + line(track.album.is_some()) + line(stream)
}

/// The title, the artists, the album, and what the stream is made of.
fn details(ui: &mut Ui, cx: &mut Cx<'_>, track: &Track, title_size: f32) {
    let title = title_galley(ui, track, title_size, ui.available_width());
    let elided = title.elided;
    let shown = ui.add(egui::Label::new(title));
    if elided {
        shown.on_hover_text(&track.title);
    }
    ui.add_space(space::XS);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, a) in track.artists.iter().enumerate() {
            if i > 0 {
                ui.label(RichText::new(", ").color(palette::text()));
            }
            let font = theme::strong(theme::size::BODY);
            match &a.id {
                Some(id) => {
                    if buttons::text_link(ui, &a.name, font, palette::text()).clicked() {
                        cx.navigate(Route::Artist(id.clone()));
                    }
                }
                None => {
                    ui.label(RichText::new(&a.name).font(font).color(palette::text()));
                }
            }
        }
    });
    if let Some(album) = &track.album {
        let font = theme::regular(theme::size::LABEL);
        match &album.id {
            Some(id) => {
                let text = common::elided_text(ui, &album.name, font.clone(), ui.available_width());
                if buttons::text_link(ui, &text, font, palette::text_dim()).clicked() {
                    cx.navigate(Route::Album(id.clone()));
                }
            }
            None => {
                ui.add(egui::Label::new(RichText::new(&album.name).font(font).color(palette::text_dim())).truncate());
            }
        }
    }
    if let Some(stream) = &cx.player.snapshot.stream {
        ui.add_space(space::XS);
        let mut parts = vec![format!("{:?}", stream.codec).to_uppercase(), format::bitrate(stream.bitrate)];
        if let Some(sr) = stream.sample_rate {
            parts.push(format!("{} kHz", format::decimal(f64::from(sr) / 1000.0)));
        }
        if stream.cached {
            parts.push(tr("Cached").into());
        }
        common::meta_row(ui, &parts, palette::text_faint());
    }
    if let Some(err) = cx.player.problem() {
        ui.add_space(space::S);
        ui.add(egui::Label::new(RichText::new(err).color(palette::danger())).wrap());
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
    use gengfi_model::Command;

    #[test]
    fn synced_line_lookup() {
        let lines: Vec<LyricLine> =
            [0u64, 1000, 5000].iter().map(|&s| LyricLine { start_ms: s, ..Default::default() }).collect();
        assert_eq!(active_line(&lines, 0), Some(0));
        assert_eq!(active_line(&lines, 999), Some(0));
        assert_eq!(active_line(&lines, 1000), Some(1));
        assert_eq!(active_line(&lines, 60_000), Some(2));
        let late: Vec<LyricLine> = vec![LyricLine { start_ms: 2000, ..Default::default() }];
        assert_eq!(active_line(&late, 1000), None);
        assert_eq!(active_line(&[], 1000), None);
    }

    #[test]
    fn the_lyrics_are_beside_the_cover_with_the_queue_open() {
        let mut page = NowPlayingPage::default();
        // The room left by the sidebar and the queue in the default window.
        let mut stage = crate::testing::Stage::new(vec2(676.0, 600.0));
        stage.load(crate::testing::song("v1", "Song"));
        stage.frame(vec![], &mut |ui, cx| page.show(ui, cx));
        let (title, lyrics) = (stage.find("Song").rect, stage.find("Lyrics").rect);
        assert!(lyrics.left() > title.left() + 200.0 && lyrics.top() < title.top(), "{title:?} {lyrics:?}");
    }

    #[test]
    fn the_lyrics_let_the_user_read_ahead() {
        let line = |i: u64| LyricLine { start_ms: i * 2_000, text: format!("Line {i}"), ..Default::default() };
        let lyrics = Lyrics { synced: (0..100).map(line).collect(), ..Default::default() };
        let mut page = NowPlayingPage {
            lyrics_for: Some("v1".into()),
            lyrics: Loadable::Ready(Some(lyrics)),
            ..Default::default()
        };
        let mut stage = crate::testing::Stage::new(vec2(1_000.0, 600.0));
        stage.load(crate::testing::song("v1", "Song"));
        let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| page.show(ui, cx);
        let sing = |stage: &mut crate::testing::Stage, line: u64| stage.player.snapshot.position_ms = line * 2_000;

        sing(&mut stage, 20);
        stage.wait(1_000, &mut draw);
        assert!(stage.reads("Line 20") && !stage.reads("Line 40"), "{:?}", stage.texts);
        stage.wheel(egui::pos2(800.0, 400.0), -900.0, &mut draw);
        stage.wait(1_000, &mut draw);
        assert!(!stage.reads("Line 20") && stage.reads("Line 40"), "{:?}", stage.texts);
        sing(&mut stage, 21);
        stage.wait(1_000, &mut draw);
        assert!(!stage.reads("Line 21") && stage.reads("Line 40"), "the user is still reading: {:?}", stage.texts);
        // Then the lyrics go along with the music again.
        stage.wait(4_000, &mut draw);
        sing(&mut stage, 24);
        stage.wait(1_000, &mut draw);
        assert!(stage.reads("Line 24"), "{:?}", stage.texts);
        // A line picked further on: at once.
        stage.wheel(egui::pos2(800.0, 400.0), -900.0, &mut draw);
        stage.wait(500, &mut draw);
        stage.click("Line 44", &mut draw);
        assert!(matches!(stage.intents[..], [crate::views::Intent::Command(Command::Seek { position_ms: 88_000 })]));
        sing(&mut stage, 60);
        stage.wait(1_000, &mut draw);
        assert!(stage.reads("Line 60"), "{:?}", stage.texts);
    }

    #[test]
    fn the_line_stays_in_sight_when_the_page_changes_width() {
        let long = |i: u64| LyricLine {
            start_ms: i * 2_000,
            text: format!("Line {i} is a long line that needs two rows once there is less room for it"),
            ..Default::default()
        };
        let lyrics = Lyrics { synced: (0..100).map(long).collect(), ..Default::default() };
        let mut page = NowPlayingPage {
            lyrics_for: Some("v1".into()),
            lyrics: Loadable::Ready(Some(lyrics)),
            ..Default::default()
        };
        let mut stage = crate::testing::Stage::new(vec2(1_800.0, 600.0));
        stage.load(crate::testing::song("v1", "Song"));
        stage.player.snapshot.position_ms = 60 * 2_000;
        let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| page.show(ui, cx);
        let sees = |stage: &crate::testing::Stage| stage.texts.iter().any(|t| t.starts_with("Line 60 "));
        stage.wait(1_000, &mut draw);
        assert!(sees(&stage), "{:?}", stage.texts);
        // The queue opens beside it, the song being paused.
        stage.size.x = 900.0;
        stage.wait(1_000, &mut draw);
        assert!(sees(&stage), "{:?}", stage.texts);
    }

    #[test]
    fn timing_steps_stay_in_range() {
        let c = LyricsChoice { version: LyricsPick::Ytm, offset_ms: 0 };
        assert_eq!(shifted(c, 500), LyricsChoice { version: LyricsPick::Ytm, offset_ms: 500 });
        assert_eq!(shifted(shifted(c, -500), -500).offset_ms, -1_000);
        let edge = LyricsChoice { offset_ms: LYRICS_OFFSET_MAX_MS, ..c };
        assert_eq!(shifted(edge, 500).offset_ms, LYRICS_OFFSET_MAX_MS);
        assert_eq!(shifted(LyricsChoice { offset_ms: -LYRICS_OFFSET_MAX_MS, ..c }, -500).offset_ms, -5_000);
    }

    #[test]
    fn offset_texts() {
        assert_eq!(offset_text(0, Lang::En), "0");
        assert_eq!(offset_text(500, Lang::En), "+0.5");
        assert_eq!(offset_text(-1_500, Lang::En), "-1.5");
        assert_eq!(offset_text(2_000, Lang::En), "+2");
        assert_eq!(offset_text(-500, Lang::Fr), "-0,5");
    }

    #[test]
    fn version_menu_lines() {
        let v = LyricsVersion {
            version: LyricsPick::Lrclib(3),
            track: "Song".into(),
            artist: "Band".into(),
            album: Some("Album".into()),
            duration_ms: Some(200_000),
            synced: true,
            ..Default::default()
        };
        assert_eq!(version_lines(&v), ("Song – Band".into(), "LRCLIB · Album · 3:20 · Synced".into()));
        let yt = LyricsVersion { version: LyricsPick::Ytm, track: "Song".into(), ..Default::default() };
        assert_eq!(version_lines(&yt), ("Song".into(), "YouTube Music · Text only".into()));
    }
}
