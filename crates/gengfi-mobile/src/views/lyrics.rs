//! The song's words, in the full-screen player.

use super::{lerp_color, touch_scroll, touch_scrolled};
use crate::app::{DIM, Loadable, MobileApp, TEXT, accent};
use crate::i18n::tr;
use egui::text::LayoutJob;
use egui::{Align, Color32, FontId, Galley, Rect, Sense, TextFormat, Ui, pos2, vec2};
use gengfi_model::{LyricLine, Lyrics, LyricsTranslation, VideoId};
use std::sync::Arc;

/// Lyrics timed line by line stay where a finger left them for this long (s).
const READING: f64 = 4.0;

/// The song's words in `rect`: timed ones go along with the song, plain ones
/// are only scrolled.
pub fn show(ui: &mut Ui, app: &mut MobileApp, rect: Rect) {
    let (song, lyrics) = match &app.lyrics {
        Some((song, Loadable::Ready(l))) => (song.clone(), l.clone()),
        Some((_, Loadable::Failed(e))) => {
            if failed(ui, rect, &crate::messages::error(e)) {
                app.lyrics = None;
            }
            return;
        }
        _ => return centered(ui, rect, "…"),
    };
    let Some(lyrics) = lyrics.as_ref() else { return centered(ui, rect, tr("No lyrics for this song")) };
    app.want_translation();
    ui.painter().rect_filled(rect, 18.0, Color32::from_black_alpha(60));
    let translation = match (&app.translation, app.look.lyrics_translate) {
        (Some((id, Loadable::Ready(t))), true) if *id == song => Some(t.clone()).filter(|t| !t.same_language()),
        _ => None,
    };
    let translation = translation.as_deref();
    if lyrics.synced.is_empty() {
        plain(ui, app, rect, &song, lyrics, translation);
    } else {
        timed(ui, app, rect, &song, lyrics, translation);
    }
    translate_button(ui, app, rect);
}

/// The words' place in the lyrics' `rect`: room at the top for "Translate".
fn inside(rect: Rect) -> Rect {
    Rect::from_min_max(pos2(rect.min.x + 18.0, rect.min.y + 44.0), pos2(rect.max.x - 18.0, rect.max.y - 16.0))
}

/// Where a finger moves the lyrics: not through a sheet open over them.
fn reach(app: &MobileApp, rect: Rect) -> Rect {
    if app.sheet.is_some() { Rect::NOTHING } else { rect }
}

fn translated(translation: Option<&LyricsTranslation>, i: usize) -> Option<&str> {
    translation?.lines.get(i)?.as_deref()
}

/// Timed lyrics, between two frames.
#[derive(Clone)]
struct Place {
    song: VideoId,
    /// The line in the middle (2.5: halfway between the third and the fourth).
    line: f32,
    /// A finger put it there: the lyrics go along with the song again then (s).
    until: Option<f64>,
}

/// A line of timed lyrics, laid out.
struct Block {
    /// As large as when it is sung: its rows, and its room, never change.
    text: Arc<Galley>,
    /// Its reading in Latin letters (Japanese), then its translation.
    under: Vec<Arc<Galley>>,
    height: f32,
}

/// Timed lyrics: the line being sung is lit, in the middle. A finger moves
/// them to read ahead, a tap on a line goes there in the song.
fn timed(
    ui: &mut Ui,
    app: &mut MobileApp,
    rect: Rect,
    song: &VideoId,
    lyrics: &Lyrics,
    translation: Option<&LyricsTranslation>,
) {
    let inner = inside(rect);
    let painter = ui
        .painter()
        .with_clip_rect(Rect::from_min_max(pos2(rect.min.x + 4.0, rect.min.y + 40.0), rect.max - vec2(4.0, 4.0)));
    let (halign, x) =
        if app.look.lyrics_center { (Align::Center, inner.center().x) } else { (Align::LEFT, inner.min.x) };
    let lay = |mut job: LayoutJob| {
        job.halign = halign;
        job.wrap.max_width = inner.width();
        painter.layout_job(job)
    };
    let size = app.look.lyrics_points();
    let (small, gap) = (size * 0.78, size * 0.8);
    let blocks: Vec<Block> = lyrics
        .synced
        .iter()
        .enumerate()
        .map(|(i, line)| {
            let text = lay(sung(line, 0, size));
            let under = |text: &str, italics| {
                let format = TextFormat { italics, ..TextFormat::simple(FontId::proportional(small), TEXT) };
                lay(LayoutJob::single_section(text.to_owned(), format))
            };
            let latin = line.romaji.as_deref().map(|t| under(t, false));
            let under: Vec<_> = latin.into_iter().chain(translated(translation, i).map(|t| under(t, true))).collect();
            let height = text.size().y + under.iter().map(|g| g.size().y + small * 0.15).sum::<f32>();
            Block { text, under, height }
        })
        .collect();
    // The middle of each line, from the top of the first one.
    let mut end = 0.0;
    let middles: Vec<f32> = blocks
        .iter()
        .map(|b| {
            end += b.height + gap;
            end - (b.height + gap) / 2.0
        })
        .collect();

    let position = app.position_ms();
    let now = lyrics.synced.iter().rposition(|l| l.start_ms <= position);
    let followed = now.unwrap_or(0) as f32;
    let id = ui.scope_id().with("lyrics-place");
    let known = ui.data(|d| d.get_temp::<Place>(id)).filter(|p| &p.song == song);
    // Glides from line to line, but not from the song before.
    let glide = if known.is_some() { 0.35 } else { 0.0 };
    let mut place = known.unwrap_or_else(|| Place { song: song.clone(), line: followed, until: None });
    let reach = reach(app, rect);
    let step = touch_scroll(ui, ("lyrics-scroll", song), reach);
    let (time, held, moved) = ui.input(|i| {
        let p = &i.pointer;
        let held = p.primary_down() && p.press_origin().is_some_and(|from| reach.contains(from));
        (i.time, held, p.is_decidedly_dragging())
    });
    let line = if step == 0.0 { place.line } else { line_at(&middles, height_of(&middles, place.line) - step) };
    let moves = line != place.line;
    place.line = line;
    if moves || (held && place.until.is_some()) {
        place.until = Some(time + READING);
    } else if app.playing() && place.until.is_some_and(|until| time >= until) {
        place.until = None;
    }
    let (line, secs) = if place.until.is_some() { (place.line, 0.0) } else { (followed, glide) };
    place.line = ui.ctx().animate_value_with_time(id, line, secs);

    let top = inner.center().y - height_of(&middles, place.line);
    for (i, ((line, block), middle)) in lyrics.synced.iter().zip(&blocks).zip(&middles).enumerate() {
        let mut y = top + middle - block.height / 2.0;
        let room = Rect::from_min_max(
            pos2(rect.min.x + 8.0, y - gap / 2.0),
            pos2(rect.max.x - 8.0, y + block.height + gap / 2.0),
        );
        if !room.intersects(painter.clip_rect()) {
            continue;
        }
        let r = ui.interact(room.intersect(painter.clip_rect()), id.with(i), Sense::click());
        if r.is_pointer_button_down_on() && !moved {
            painter.rect_filled(room, 12.0, Color32::from_white_alpha(14));
        }
        if r.clicked() {
            place.until = None;
            app.seek(line.start_ms);
            ui.ctx().request_repaint();
        }
        let lit = now == Some(i);
        let color = match now {
            _ if lit => TEXT,
            Some(now) if i < now => TEXT.gamma_multiply(0.35),
            _ => TEXT.gamma_multiply(0.55),
        };
        let text = if lit {
            lay(sung(line, position, size))
        } else {
            // Smaller, on the same rows.
            let rows: Vec<String> = block.text.rows.iter().map(|r| r.text()).collect();
            lay(LayoutJob::single_section(rows.join("\n"), TextFormat::simple(FontId::proportional(size), color)))
        };
        painter.galley(pos2(x, y + (block.text.size().y - text.size().y) / 2.0), text, color);
        y += block.text.size().y;
        for under in &block.under {
            y += small * 0.15;
            painter.galley_with_override_text_color(pos2(x, y), under.clone(), color.gamma_multiply(0.7));
            y += under.size().y;
        }
    }
    touch_scrolled(ui, ("lyrics-scroll", song), reach, height_of(&middles, place.line));
    ui.data_mut(|d| d.insert_temp(id, place));
    if app.playing() {
        let by_word = now.is_some_and(|i| !lyrics.synced[i].words.is_empty());
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(if by_word { 40 } else { 100 }));
    }
}

/// A line as it is sung at `position`: larger, and with the timing of its
/// words, lit up to the one being sung.
fn sung(line: &LyricLine, position: u64, size: f32) -> LayoutJob {
    let format = |color| TextFormat::simple(FontId::proportional(size + 3.0), color);
    let mut job = LayoutJob::default();
    for (word, progress) in line.word_progress(position) {
        job.append(&word.text, 0.0, format(lerp_color(TEXT.gamma_multiply(0.4), TEXT, progress)));
    }
    if line.words.is_empty() {
        // Nothing to sing: only music.
        let text = if line.text.trim().is_empty() { "♪" } else { &line.text };
        job.append(text, 0.0, format(TEXT));
    }
    job
}

/// How far down `line` is (2.5: halfway between the third and the fourth),
/// the lines being at `middles`.
fn height_of(middles: &[f32], line: f32) -> f32 {
    let i = (line as usize).min(middles.len() - 1);
    let next = middles.get(i + 1).unwrap_or(&middles[i]);
    egui::lerp(middles[i]..=*next, line.fract())
}

/// The other way round: the line at `height`, or the closest one.
fn line_at(middles: &[f32], height: f32) -> f32 {
    let i = middles.partition_point(|m| *m <= height).saturating_sub(1);
    let into = middles.get(i + 1).map_or(0.0, |next| egui::remap_clamp(height, middles[i]..=*next, 0.0..=1.0));
    i as f32 + into
}

/// Lyrics without timing: a text to scroll, from its top for each song.
fn plain(
    ui: &mut Ui,
    app: &MobileApp,
    rect: Rect,
    song: &VideoId,
    lyrics: &Lyrics,
    translation: Option<&LyricsTranslation>,
) {
    let inner = inside(rect);
    let size = app.look.lyrics_points();
    let step = touch_scroll(ui, ("lyrics-scroll", song), reach(app, rect));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    let mut job = LayoutJob::default();
    for (i, line) in lyrics.text.lines().enumerate() {
        let mut main = TextFormat::simple(FontId::proportional(size), TEXT);
        main.line_height = Some(size * 1.55);
        job.append(line, 0.0, main);
        job.append("\n", 0.0, TextFormat::simple(FontId::proportional(size), TEXT));
        if let Some(t) = translated(translation, i) {
            let mut format = TextFormat::simple(FontId::proportional(size * 0.8), DIM);
            format.italics = true;
            job.append(t, 0.0, format);
            job.append("\n", 0.0, TextFormat::simple(FontId::proportional(size * 0.8), DIM));
        }
    }
    egui::ScrollArea::vertical()
        .id_salt(("lyrics", song))
        .animated(step == 0.0)
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..Default::default()
        })
        .show(&mut child, |ui| {
            if step != 0.0 {
                ui.scroll_with_delta_animation(vec2(0.0, step), egui::style::ScrollAnimation::none());
            }
            ui.set_width(inner.width());
            let halign = if app.look.lyrics_center { Align::Center } else { Align::LEFT };
            ui.with_layout(egui::Layout::top_down(halign), |ui| ui.label(job));
        });
}

/// "Translate", at the top right of the lyrics, with what came of it.
fn translate_button(ui: &mut Ui, app: &mut MobileApp, rect: Rect) {
    let on = app.look.lyrics_translate;
    let loading = on && matches!(app.translation, Some((_, Loadable::Loading)));
    let label = if loading { tr("Translating…") } else { tr("Translate") };
    let font = FontId::proportional(13.5);
    let width = ui.fonts_mut(|f| f.layout_no_wrap(label.to_owned(), font.clone(), TEXT).size().x) + 24.0;
    let button = Rect::from_min_size(pos2(rect.max.x - width - 10.0, rect.min.y + 10.0), vec2(width, 28.0));
    let r = ui.interact(button, ui.scope_id().with("lyrics-translate"), Sense::click());
    let (fill, text) = if on { (accent(), Color32::BLACK) } else { (Color32::from_white_alpha(28), TEXT) };
    ui.painter().rect_filled(button, 14.0, fill);
    ui.painter().text(button.center(), egui::Align2::CENTER_CENTER, label, font, text);
    if r.clicked() {
        // One that failed is asked again when turned back on.
        app.translation.take_if(|(_, t)| matches!(t, Loadable::Failed(_)));
        let look = crate::look::Look { lyrics_translate: !on, ..app.look.clone() };
        let ctx = ui.ctx().clone();
        app.set_look(&ctx, look);
    }
    let note = match &app.translation {
        _ if !on => None,
        Some((_, Loadable::Ready(t))) if t.same_language() => Some(tr("Already in your language")),
        Some((_, Loadable::Failed(e))) if e.message.contains("allowance") => {
            Some(tr("Free translations used up for today"))
        }
        Some((_, Loadable::Failed(_))) => Some(tr("Translation unavailable")),
        _ => None,
    };
    if let Some(note) = note {
        // On two rows rather than under the button.
        let x = rect.min.x + 18.0;
        let note = ui.painter().layout(note.to_owned(), FontId::proportional(12.5), DIM, button.min.x - 8.0 - x);
        ui.painter().galley(pos2(x, button.center().y - note.size().y / 2.0), note, DIM);
    }
}

/// The lyrics didn't come: why, and "Try again", true once pressed.
fn failed(ui: &mut Ui, rect: Rect, why: &str) -> bool {
    let inner = inside(rect);
    let layout = egui::Layout::top_down(Align::Center);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(layout));
    ui.add_space(inner.height() * 0.3);
    ui.label(egui::RichText::new(why).size(16.0).color(DIM));
    ui.add_space(14.0);
    super::pages::pill(&mut ui, tr("Try again"), false).clicked()
}

fn centered(ui: &Ui, rect: Rect, text: &str) {
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, FontId::proportional(16.0), DIM);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Screen, Sheet};
    use crate::net::Msg;
    use crate::testing::{Phone, song};
    use egui::Pos2;
    use gengfi_model::{Command, LyricWord, PlaybackStatus, QueueSnapshot};

    /// One line every 10 s.
    fn line(i: u64) -> LyricLine {
        LyricLine { start_ms: i * 10_000, text: format!("Line {i}"), ..Default::default() }
    }

    /// As long as three lines of the screen or so.
    fn long_line(i: u64) -> LyricLine {
        let text =
            format!("Line {i} goes on and on, far past the edge of the screen, until the very last of its words");
        LyricLine { text, ..line(i) }
    }

    /// The player open on `lyrics`, its line `sung` being sung; and the
    /// place of that line.
    fn singing(lyrics: Lyrics, sung: u64) -> (Phone, Pos2) {
        let text = lyrics.synced[sung as usize].text.clone();
        let mut phone = Phone::playing(gengfi_model::Track { duration_ms: Some(3_600_000), ..song("v1", "Aerials") });
        phone.app.lyrics = Some(("v1".into(), Loadable::Ready(Arc::new(Some(lyrics)))));
        phone.app.show_lyrics = true;
        phone.app.go(Screen::Player);
        player(&mut phone, PlaybackStatus::Playing, sung * 10_000);
        let middle = phone.place(&text).center();
        (phone, middle)
    }

    fn synced(lines: impl Iterator<Item = LyricLine>) -> Lyrics {
        Lyrics { synced: lines.collect(), ..Default::default() }
    }

    /// What the engine answers about the song.
    fn player(phone: &mut Phone, status: PlaybackStatus, position_ms: u64) {
        let state = gengfi_model::PlayerSnapshot { status, position_ms, ..phone.app.state.clone().unwrap() };
        phone.app.net.answer(Msg::State(Ok(Box::new(state))));
        phone.frame(vec![]);
        phone.wait(1.0);
    }

    /// A finger moving the lyrics by `by`, until they stop.
    fn scroll(phone: &mut Phone, from: Pos2, by: f32) {
        phone.swipe(from, vec2(0.0, by));
        phone.wait(1.0);
        phone.wait(1.0);
    }

    /// The line nearest to `middle`.
    fn at(phone: &Phone, middle: Pos2) -> String {
        let far = |text: &str| (phone.place(text).center().y - middle.y).abs();
        let lines = phone.texts().into_iter().filter(|t| t.starts_with("Line "));
        lines.min_by(|a, b| far(a).total_cmp(&far(b))).expect("some lyrics").to_owned()
    }

    /// Without the Internet, nobody knows whether the song has lyrics.
    #[test]
    fn lyrics_that_did_not_come_can_be_asked_again() {
        let mut phone = Phone::playing(song("v1", "Aerials"));
        phone.app.show_lyrics = true;
        phone.app.go(Screen::Player);
        phone.frame(vec![]);
        let error = gengfi_model::GengfiError::network("io: failed to lookup address information");
        phone.app.net.answer(Msg::Lyrics { id: "v1".into(), result: Err(error) });
        phone.frame(vec![]);
        assert!(!phone.reads("No lyrics for this song"));
        assert!(phone.texts().iter().any(|t| t.contains("Check your Internet connection")), "{:?}", phone.texts());
        phone.tap_text("Try again");
        phone.frame(vec![]);
        assert!(matches!(phone.app.lyrics, Some((_, Loadable::Loading))), "asked again");
    }

    #[test]
    fn a_translation_that_failed_is_asked_again_when_turned_back_on() {
        let (mut phone, _) = singing(synced((0..30).map(line)), 5);
        phone.app.look.lyrics_translate = true;
        let error = gengfi_model::GengfiError::network("io: failed to lookup address information");
        phone.app.translation = Some(("v1".into(), Loadable::Failed(error)));
        phone.frame(vec![]);
        assert!(phone.reads("Translation unavailable"));
        phone.tap_text("Translate");
        phone.tap_text("Translate");
        phone.frame(vec![]);
        assert!(matches!(phone.app.translation, Some((_, Loadable::Loading))), "asked again");
    }

    #[test]
    fn a_long_line_is_shown_whole() {
        let words = |l: LyricLine| {
            let word = |w: &str| LyricWord { start_ms: l.start_ms, end_ms: l.start_ms + 100, text: w.to_owned() };
            LyricLine { words: l.text.split_inclusive(' ').map(word).collect(), ..l }
        };
        let lines = (0..30).map(|i| if i == 8 { words(long_line(i)) } else { long_line(i) });
        let (mut phone, _) = singing(synced(lines), 5);
        // Being sung, still to come, and sung word by word.
        for (sung, next) in [(5, 6), (8, 9)] {
            player(&mut phone, PlaybackStatus::Playing, sung * 10_000);
            let [sung, next] = [sung, next].map(|i| {
                let text = long_line(i).text;
                assert!(phone.reads(&text), "{text}: {:?}", phone.texts());
                phone.place(&text)
            });
            assert!(sung.bottom() < next.top(), "one over the other: {sung:?} {next:?}");
            assert!(sung.right() < phone.size.x - 24.0 && next.right() < phone.size.x - 24.0, "{sung:?} {next:?}");
        }
    }

    #[test]
    fn a_long_translation_is_shown_whole() {
        let translated =
            |i: u64| format!("Ligne {i}, bien trop longue elle aussi pour tenir dans la largeur de l'écran");
        let (mut phone, _) = singing(synced((0..30).map(line)), 5);
        phone.app.look.lyrics_translate = true;
        let lines = (0..30).map(|i| Some(translated(i))).collect();
        let translation = LyricsTranslation { lang: "fr".into(), lines, ..Default::default() };
        phone.app.translation = Some(("v1".into(), Loadable::Ready(Arc::new(translation))));
        phone.wait(1.0);
        assert!(phone.reads(&translated(5)) && phone.reads(&translated(6)), "{:?}", phone.texts());
        assert!(phone.place("Line 5").bottom() < phone.place(&translated(5)).top());
        assert!(phone.place(&translated(5)).bottom() < phone.place("Line 6").top());
    }

    /// A line gets larger when it is sung: it keeps its rows, and the lines
    /// around it don't move.
    #[test]
    fn the_lines_keep_their_places_as_the_song_goes() {
        // Of every length, some on the verge of another row.
        let grow = |i: u64| LyricLine { text: format!("Line {i} {}", "la ".repeat(i as usize)), ..line(i) };
        let (mut phone, _) = singing(synced((0..40).map(grow)), 5);
        for i in 6..30 {
            let measure = |phone: &Phone| {
                let [before, it, after] = [i - 1, i, i + 1].map(|n| phone.place(&grow(n).text));
                (after.center().y - before.center().y, it.height())
            };
            player(&mut phone, PlaybackStatus::Playing, (i - 2) * 10_000);
            let (room, height) = measure(&phone);
            player(&mut phone, PlaybackStatus::Playing, i * 10_000);
            let (sung_room, sung_height) = measure(&phone);
            assert!((sung_room - room).abs() < 1.0, "around line {i}: {room} then {sung_room}");
            assert!((1.0..1.4).contains(&(sung_height / height)), "line {i}: {height} then {sung_height}");
        }
    }

    #[test]
    fn a_finger_moves_the_lyrics_to_read_ahead() {
        let (mut phone, middle) = singing(synced((0..100).map(line)), 20);
        scroll(&mut phone, middle, -200.0);
        let ahead = at(&phone, middle);
        assert_ne!(ahead, "Line 20");
        player(&mut phone, PlaybackStatus::Playing, 210_000);
        assert_eq!(at(&phone, middle), ahead, "still being read");
        // Then the lyrics go along with the song again.
        phone.wait(4.0);
        assert_eq!(at(&phone, middle), "Line 21");
        assert!((phone.place("Line 21").center().y - middle.y).abs() < 1.0);
        player(&mut phone, PlaybackStatus::Playing, 220_000);
        assert_eq!(at(&phone, middle), "Line 22");
    }

    #[test]
    fn the_lyrics_stay_under_a_resting_finger() {
        let (mut phone, middle) = singing(synced((0..100).map(line)), 20);
        phone.drag(middle, vec2(0.0, -200.0));
        let read = at(&phone, middle);
        assert_ne!(read, "Line 20");
        phone.wait(10.0);
        assert_eq!(at(&phone, middle), read);
    }

    #[test]
    fn the_lyrics_stop_at_their_first_and_last_lines() {
        let (mut phone, middle) = singing(synced((0..100).map(line)), 2);
        for (by, end) in [(300.0, "Line 0"), (-300.0, "Line 99")] {
            for _ in 0..12 {
                scroll(&mut phone, middle, by);
            }
            assert_eq!(at(&phone, middle), end);
            assert!((phone.place(end).center().y - middle.y).abs() < 1.0, "{:?} {middle:?}", phone.place(end));
        }
    }

    #[test]
    fn a_paused_song_leaves_the_lyrics_where_they_are_read() {
        let (mut phone, middle) = singing(synced((0..100).map(line)), 20);
        player(&mut phone, PlaybackStatus::Paused, 200_000);
        scroll(&mut phone, middle, -200.0);
        let read = at(&phone, middle);
        assert_ne!(read, "Line 20");
        phone.wait(60.0);
        assert_eq!(at(&phone, middle), read);
        player(&mut phone, PlaybackStatus::Playing, 200_000);
        assert_eq!(at(&phone, middle), "Line 20");
    }

    #[test]
    fn a_tap_on_a_line_goes_there_in_the_song() {
        let (mut phone, middle) = singing(synced((0..100).map(line)), 20);
        phone.tap_text("Line 23");
        assert_eq!(phone.sent(), vec![Command::Seek { position_ms: 230_000 }]);
        phone.wait(1.0);
        assert_eq!(at(&phone, middle), "Line 23", "before the engine answers");
        // From where the lyrics were read: they follow the song at once.
        scroll(&mut phone, middle, -200.0);
        let picked = at(&phone, middle);
        phone.tap_text(&picked);
        assert!(matches!(phone.sent()[..], [Command::Seek { .. }]));
        player(&mut phone, PlaybackStatus::Playing, 500_000);
        assert_eq!(at(&phone, middle), "Line 50");
    }

    #[test]
    fn a_finger_stopping_the_lyrics_picks_no_line() {
        let (mut phone, middle) = singing(synced((0..100).map(line)), 20);
        phone.swipe(middle, vec2(0.0, -200.0));
        phone.tap(middle);
        assert_eq!(phone.sent(), vec![]);
        let stopped = at(&phone, middle);
        phone.wait(1.0);
        assert_eq!(at(&phone, middle), stopped);
        phone.tap_text(&stopped);
        assert!(matches!(phone.sent()[..], [Command::Seek { .. }]), "a new tap does");
    }

    #[test]
    fn a_tap_counts_once_the_first_line_is_reached() {
        let (mut phone, middle) = singing(synced((0..100).map(line)), 2);
        // Pushed much further than the lyrics go: they have stopped already.
        phone.swipe(middle, vec2(0.0, 300.0));
        assert_eq!(at(&phone, middle), "Line 0");
        phone.tap_text("Line 1");
        assert_eq!(phone.sent(), vec![Command::Seek { position_ms: 10_000 }]);
    }

    /// Another song playing from its start.
    fn next_song(phone: &mut Phone, lyrics: Lyrics) {
        let state = phone.app.state.as_mut().unwrap();
        state.current.as_mut().unwrap().track.video_id = "v2".into();
        state.position_ms = 0;
        phone.app.lyrics = Some(("v2".into(), Loadable::Ready(Arc::new(Some(lyrics)))));
        phone.frame(vec![]);
        phone.frame(vec![]);
    }

    #[test]
    fn another_song_starts_with_its_own_line() {
        let (mut phone, middle) = singing(synced((0..100).map(line)), 20);
        // The finger's push doesn't go on from one song to the next.
        phone.swipe(middle, vec2(0.0, -200.0));
        next_song(&mut phone, synced((0..100).map(line)));
        assert!((phone.place("Line 0").center().y - middle.y).abs() < 1.0, "{:?}", phone.place("Line 0"));
    }

    #[test]
    fn another_song_starts_at_the_top_of_its_text() {
        let text = |name: &str| (0..80).map(|i| format!("{name} {i}")).collect::<Vec<_>>().join("\n");
        let (mut phone, middle) = singing(synced((0..100).map(line)), 0);
        next_song(&mut phone, Lyrics { text: text("Word"), ..Default::default() });
        let top = phone.place(&text("Word").replace('\n', "")).top();
        scroll(&mut phone, middle, -200.0);
        assert!(phone.place(&text("Word").replace('\n', "")).top() < top - 150.0);
        phone.app.state.as_mut().unwrap().current.as_mut().unwrap().track.video_id = "v3".into();
        let other = Lyrics { text: text("Verse"), ..Default::default() };
        phone.app.lyrics = Some(("v3".into(), Loadable::Ready(Arc::new(Some(other)))));
        phone.frame(vec![]);
        assert!((phone.place(&text("Verse").replace('\n', "")).top() - top).abs() < 5.0);
    }

    #[test]
    fn a_text_is_centered_too_when_asked() {
        let (mut phone, _) = singing(synced((0..9).map(line)), 0);
        phone.app.look.lyrics_center = true;
        next_song(&mut phone, Lyrics { text: "Word".into(), ..Default::default() });
        let word = phone.place("Word").center().x;
        assert!((word - phone.size.x / 2.0).abs() < 1.0, "{word}");
    }

    /// On a narrow phone, in a language of long words.
    #[test]
    fn the_word_about_a_translation_stays_off_the_button() {
        let (mut phone, _) = singing(synced((0..9).map(line)), 0);
        phone.size.x = 320.0;
        phone.app.look.lyrics_translate = true;
        let error = gengfi_model::GengfiError::network("the free allowance is used up");
        phone.app.translation = Some(("v1".into(), Loadable::Failed(error)));
        phone.wait(1.0);
        let (note, button) = (phone.place("Free translations used up for today"), phone.place("Translate"));
        assert!(note.right() < button.left() - 12.0, "{note:?} {button:?}");
        assert!((note.center().y - button.center().y).abs() < 2.0 && note.height() < 40.0, "{note:?} {button:?}");
    }

    #[test]
    fn a_translation_coming_keeps_the_place() {
        let (mut phone, middle) = singing(synced((0..100).map(line)), 20);
        player(&mut phone, PlaybackStatus::Paused, 200_000);
        scroll(&mut phone, middle, -200.0);
        let read = at(&phone, middle);
        assert_ne!(read, "Line 20");
        phone.app.look.lyrics_translate = true;
        let lines = (0..100).map(|i| Some(format!("Ligne {i}"))).collect();
        let translation = LyricsTranslation { lang: "fr".into(), lines, ..Default::default() };
        phone.app.translation = Some(("v1".into(), Loadable::Ready(Arc::new(translation))));
        phone.wait(1.0);
        assert!(phone.texts().iter().any(|t| t.starts_with("Ligne ")), "{:?}", phone.texts());
        assert_eq!(at(&phone, middle), read);
    }

    /// The engine has moved the lines already ([`Lyrics::offset_ms`]).
    #[test]
    fn a_timing_shift_counts_once() {
        let lyrics = Lyrics { offset_ms: -3_000, ..synced((0..100).map(line)) };
        let (phone, middle) = singing(lyrics, 20);
        let [sung, next] = ["Line 20", "Line 21"].map(|l| phone.place(l));
        assert!(sung.height() > next.height(), "{sung:?} {next:?}");
        assert_eq!(at(&phone, middle), "Line 20");
    }

    #[test]
    fn no_line_is_lit_before_the_first_one() {
        let (mut phone, middle) = singing(synced((1..100).map(line)), 0);
        let heights = |phone: &Phone| ["Line 1", "Line 2"].map(|l| phone.place(l).height());
        player(&mut phone, PlaybackStatus::Playing, 2_000);
        let [first, second] = heights(&phone);
        assert_eq!(first, second);
        assert_eq!(at(&phone, middle), "Line 1", "ready to be sung");
        player(&mut phone, PlaybackStatus::Playing, 10_000);
        let [first, second] = heights(&phone);
        assert!(first > second);
    }

    #[test]
    fn a_pause_in_the_song_shows_a_note() {
        let lines = (0..30).map(|i| if i == 6 { LyricLine { text: " ".into(), ..line(i) } } else { line(i) });
        let (phone, _) = singing(synced(lines), 5);
        assert!(phone.reads("♪"), "{:?}", phone.texts());
    }

    #[test]
    fn a_list_scrolled_over_the_lyrics_leaves_them_still() {
        let (mut phone, middle) = singing(synced((0..100).map(line)), 20);
        phone.app.queue = Loadable::Ready(Arc::new(QueueSnapshot::default()));
        phone.app.sheet = Some(Sheet::Queue);
        phone.frame(vec![]);
        phone.frame(vec![]);
        phone.swipe(middle + vec2(0.0, 60.0), vec2(0.0, -200.0));
        assert_eq!(at(&phone, middle), "Line 20");
    }
}
