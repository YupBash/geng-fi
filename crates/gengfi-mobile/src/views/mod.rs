//! Screens and the pieces they share, sized for fingers.

pub mod pages;
pub mod player;

use crate::app::{DIM, MobileApp, SURFACE, Screen, TEXT, accent, bg};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use egui::{Color32, FontId, Rect, Response, RichText, Sense, Ui, pos2, vec2};
use gengfi_model::{Command, MediaItem, Track};

pub const NAV_HEIGHT: f32 = 64.0;
pub const MINI_HEIGHT: f32 = 66.0;
pub const PAD: f32 = 16.0;

pub fn style(ctx: &egui::Context) {
    ctx.set_visuals(egui::Visuals::dark());
    ctx.global_style_mut(|s| {
        use egui::TextStyle::*;
        s.text_styles.insert(Body, FontId::proportional(16.0));
        s.text_styles.insert(Button, FontId::proportional(16.0));
        s.text_styles.insert(Heading, FontId::proportional(26.0));
        s.text_styles.insert(Small, FontId::proportional(13.0));
        s.spacing.item_spacing = vec2(10.0, 10.0);
        s.spacing.button_padding = vec2(16.0, 10.0);
        s.spacing.interact_size.y = 44.0;
        s.spacing.scroll.floating = true;
        s.visuals.panel_fill = bg();
        s.visuals.window_fill = SURFACE;
        s.visuals.override_text_color = Some(TEXT);
        s.visuals.selection.bg_fill = accent();
        s.visuals.widgets.inactive.weak_bg_fill = SURFACE;
        s.visuals.widgets.inactive.corner_radius = 22.0.into();
        s.visuals.widgets.hovered.corner_radius = 22.0.into();
        s.visuals.widgets.active.corner_radius = 22.0.into();
    });
    add_system_fonts(ctx);
}

/// Android's fonts for scripts egui's own don't cover (Japanese, Korean, Arabic...).
fn add_system_fonts(ctx: &egui::Context) {
    let candidates = [
        "/system/fonts/NotoSansCJK-Regular.ttc",
        "/system/fonts/NotoSansArabic-Regular.ttf",
        "/system/fonts/NotoSansDevanagari-Regular.ttf",
        "/system/fonts/NotoSansThai-Regular.ttf",
        "/system/fonts/NotoSansHebrew-Regular.ttf",
    ];
    let mut fonts = egui::FontDefinitions::default();
    let mut added = false;
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let name = path.rsplit('/').next().unwrap_or(path).to_owned();
            fonts.font_data.insert(name.clone(), std::sync::Arc::new(egui::FontData::from_owned(bytes)));
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(family).or_default().push(name.clone());
            }
            added = true;
        }
    }
    if added {
        ctx.set_fonts(fonts);
    }
}

pub fn bottom_height(has_track: bool) -> f32 {
    NAV_HEIGHT + if has_track { MINI_HEIGHT } else { 0.0 }
}

pub fn starting(ui: &mut Ui) {
    ui.centered_and_justified(|ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() / 2.0 - 40.0);
            ui.spinner();
            ui.label(RichText::new(tr("Starting Geng-fi…")).color(DIM));
        });
    });
}

pub fn toast(ctx: &egui::Context, text: &str) {
    egui::Area::new(egui::Id::unique("toast"))
        .anchor(egui::Align2::CENTER_BOTTOM, vec2(0.0, -(NAV_HEIGHT + MINI_HEIGHT + 16.0)))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::new().fill(Color32::from_rgb(0x2A, 0x2A, 0x31)).corner_radius(14.0).inner_margin(12.0).show(
                ui,
                |ui| {
                    ui.set_max_width(320.0);
                    ui.label(text);
                },
            );
        });
}

/// The current page with its title bar.
pub fn page(ui: &mut Ui, app: &mut MobileApp, screen: &Screen) {
    ui.add_space(8.0);
    // Scrolled by hand: egui won't drag a list from a finger on a button,
    // and most of a page is buttons (songs, cards).
    let area = ui.available_rect_before_wrap();
    let fling_id = ui.make_persistent_id(("fling", format!("{screen:?}")));
    let mut fling: f32 = ui.data(|d| d.get_temp(fling_id)).unwrap_or(0.0);
    if ui.input(|i| i.pointer.any_pressed()) {
        // A new touch stops the glide.
        fling = 0.0;
    }
    let delta = ui.input(|i| {
        let p = &i.pointer;
        match (p.press_origin(), p.interact_pos()) {
            (Some(from), Some(now)) if p.primary_down() && area.contains(from) => {
                let moved = now - from;
                let vertical = moved.y.abs() >= moved.x.abs() && moved.y.abs() > 10.0;
                Some(if vertical { p.delta().y } else { 0.0 })
            }
            _ => None,
        }
    });
    let released = ui.input(|i| i.pointer.any_released());
    let step = match delta {
        Some(dy) => {
            // Points per second, for the glide after the finger lifts.
            let dt = ui.input(|i| i.stable_dt).max(1.0 / 120.0);
            if dy != 0.0 {
                fling = fling * 0.5 + dy / dt * 0.5;
            }
            dy
        }
        None if released => fling * 0.016,
        None => {
            let dt = ui.input(|i| i.stable_dt).min(0.05);
            fling *= (1.0f32 - 4.0 * dt).max(0.0);
            if fling.abs() < 20.0 {
                fling = 0.0;
            }
            fling * dt
        }
    };
    if delta.is_some() && delta != Some(0.0) || fling != 0.0 {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(fling_id, if delta.is_some() && released { 0.0 } else { fling }));
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..Default::default()
        })
        .show(ui, |ui| {
            if step != 0.0 {
                ui.scroll_with_delta(egui::vec2(0.0, step));
            }
            ui.set_width(ui.available_width());
            match screen {
                Screen::Home => pages::home(ui, app),
                Screen::Search => pages::search(ui, app),
                Screen::Library => pages::library(ui, app),
                Screen::Detail(_) => pages::detail(ui, app),
                Screen::Settings => pages::settings(ui, app),
                Screen::Player => {}
            }
            ui.add_space(24.0);
        });
}

/// A page title with an optional back arrow and settings gear.
pub fn header(ui: &mut Ui, app: &mut MobileApp, title: &str, back: bool) {
    ui.horizontal(|ui| {
        ui.add_space(if back { 4.0 } else { PAD });
        if back && icon_button(ui, Icon::Back, 44.0, TEXT).clicked() {
            app.back();
        }
        ui.label(RichText::new(title).font(FontId::proportional(26.0)).strong());
        if !back {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(8.0);
                if icon_button(ui, Icon::Settings, 44.0, DIM).clicked() {
                    app.go(Screen::Settings);
                }
            });
        }
    });
    ui.add_space(6.0);
}

pub fn icon_button(ui: &mut Ui, icon: Icon, size: f32, color: Color32) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    if r.is_pointer_button_down_on() {
        ui.painter().circle_filled(rect.center(), size / 2.0, Color32::from_white_alpha(18));
    }
    icons::paint(ui.painter(), rect.shrink(size * 0.22), icon, color);
    r
}

pub fn section(ui: &mut Ui, title: &str) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.add_space(PAD);
        ui.label(RichText::new(title).font(FontId::proportional(20.0)).strong());
    });
}

pub fn dim(ui: &mut Ui, text: &str) {
    padded(ui, |ui| {
        ui.label(RichText::new(text).color(DIM));
    });
}

/// Content kept [`PAD`] away from both sides of the screen, wrapped lines too.
pub fn padded<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(PAD as i8, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn loading(ui: &mut Ui) {
    ui.add_space(30.0);
    ui.vertical_centered(|ui| ui.spinner());
}

/// One line: cover, two lines of text; the whole row is a button.
pub fn row(
    ui: &mut Ui,
    app: &mut MobileApp,
    thumbs: &[gengfi_model::Thumbnail],
    title: &str,
    subtitle: &str,
    round: bool,
    current: bool,
) -> Response {
    let w = ui.available_width();
    let (rect, r) = ui.allocate_exact_size(vec2(w, 64.0), Sense::click());
    // Off screen: nothing to lay out (long lists stay fast while scrolling).
    if !ui.is_rect_visible(rect) {
        return r;
    }
    if r.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, 0.0, Color32::from_white_alpha(10));
    }
    let art = Rect::from_min_size(pos2(rect.min.x + PAD, rect.min.y + 6.0), vec2(52.0, 52.0));
    app.art.paint(ui, &app.net, art, thumbs, if round { 26.0 } else { 6.0 });
    let x = art.max.x + 12.0;
    let width = rect.max.x - x - PAD;
    let color = if current { accent() } else { TEXT };
    text_line(ui, pos2(x, rect.min.y + 12.0), title, 16.0, color, width);
    text_line(ui, pos2(x, rect.min.y + 35.0), subtitle, 14.0, DIM, width);
    r
}

/// Text cut with "…" to `width`.
pub fn text_line(ui: &Ui, pos: egui::Pos2, text: &str, size: f32, color: Color32, width: f32) {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat::simple(FontId::proportional(size), color),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(10.0));
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    ui.painter().galley(pos, galley, color);
}

pub fn artists(track: &Track) -> String {
    track.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")
}

/// A list of songs: a tap plays from there.
pub fn tracks(ui: &mut Ui, app: &mut MobileApp, tracks: &[Track], play: impl Fn(usize) -> Command) {
    let current = app.current().map(|t| t.video_id.clone());
    for (i, t) in tracks.iter().enumerate() {
        let here = current.as_ref() == Some(&t.video_id);
        if row(ui, app, &t.thumbnails, &t.title, &artists(t), false, here).clicked() {
            app.command(play(i));
        }
    }
}

/// What tapping a home or search item does.
pub fn open_item(app: &mut MobileApp, item: &MediaItem) {
    use crate::app::DetailKey;
    match item {
        MediaItem::Track(t) => {
            app.command(Command::PlayTracks { tracks: vec![t.clone()], start_index: 0, origin_title: None })
        }
        MediaItem::Album(a) => app.go(Screen::Detail(DetailKey::Album(a.id.clone()))),
        MediaItem::Artist(a) => app.go(Screen::Detail(DetailKey::Artist(a.id.clone()))),
        MediaItem::Playlist(p) => app.go(Screen::Detail(DetailKey::Playlist(p.id.clone()))),
    }
}

pub fn item_subtitle(item: &MediaItem) -> String {
    match item {
        MediaItem::Track(t) => artists(t),
        MediaItem::Album(a) => a.artists.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", "),
        MediaItem::Artist(a) => a.subtitle.clone().unwrap_or_else(|| tr("Artist").to_owned()),
        MediaItem::Playlist(p) => p.author.clone().or_else(|| p.subtitle.clone()).unwrap_or_default(),
    }
}

/// The mini player and the tabs.
pub fn bottom(ui: &mut Ui, app: &mut MobileApp, screen: &Screen) {
    let rect = ui.max_rect();
    ui.painter().rect_filled(rect, 0.0, Color32::from_rgb(0x10, 0x10, 0x13));
    let mut y = rect.min.y;
    if let Some(track) = app.current().cloned() {
        let mini = Rect::from_min_size(pos2(rect.min.x, y), vec2(rect.width(), MINI_HEIGHT));
        y += MINI_HEIGHT;
        let r = ui.interact(mini, ui.scope_id().with("mini"), Sense::click_and_drag());
        let art = Rect::from_min_size(mini.min + vec2(12.0, 9.0), vec2(48.0, 48.0));
        app.art.paint(ui, &app.net, art, &track.thumbnails, 6.0);
        let text_w = mini.width() - 48.0 - 24.0 - 116.0;
        text_line(ui, pos2(art.max.x + 12.0, mini.min.y + 13.0), &track.title, 15.0, TEXT, text_w);
        text_line(ui, pos2(art.max.x + 12.0, mini.min.y + 35.0), &artists(&track), 13.0, DIM, text_w);
        // Progress along the top edge.
        if let Some(d) = app.state.as_ref().and_then(|s| s.duration_ms).filter(|d| *d > 0) {
            let f = app.position_ms() as f32 / d as f32;
            let line = Rect::from_min_size(mini.min, vec2(mini.width() * f.clamp(0.0, 1.0), 2.0));
            ui.painter().rect_filled(line, 0.0, accent());
        }
        let play = Rect::from_center_size(pos2(mini.max.x - 92.0, mini.center().y), vec2(48.0, 48.0));
        let next = Rect::from_center_size(pos2(mini.max.x - 36.0, mini.center().y), vec2(48.0, 48.0));
        let pr = ui.interact(play, ui.scope_id().with("mini-play"), Sense::click());
        let nr = ui.interact(next, ui.scope_id().with("mini-next"), Sense::click());
        icons::paint(ui.painter(), play.shrink(11.0), if app.playing() { Icon::Pause } else { Icon::Play }, TEXT);
        icons::paint(ui.painter(), next.shrink(13.0), Icon::Next, TEXT);
        if pr.clicked() {
            app.command(Command::TogglePlay);
        } else if nr.clicked() {
            app.command(Command::Next);
        } else if r.clicked() || r.drag_delta().y < -6.0 {
            app.go(Screen::Player);
        }
    }
    let tabs = [
        (Icon::Home, tr("Home"), Screen::Home),
        (Icon::Search, tr("Search"), Screen::Search),
        (Icon::Library, tr("Library"), Screen::Library),
        (Icon::Play, tr("Now playing"), Screen::Player),
    ];
    let w = rect.width() / tabs.len() as f32;
    let root = app.stack.first().cloned().unwrap_or(Screen::Home);
    for (i, (icon, label, target)) in tabs.into_iter().enumerate() {
        let cell = Rect::from_min_size(pos2(rect.min.x + w * i as f32, y), vec2(w, NAV_HEIGHT));
        let selected = target == root && !matches!(screen, Screen::Settings);
        let color = if selected { accent() } else { DIM };
        icons::paint(
            ui.painter(),
            Rect::from_center_size(cell.center() - vec2(0.0, 10.0), vec2(26.0, 26.0)),
            icon,
            color,
        );
        ui.painter().text(
            cell.center() + vec2(0.0, 16.0),
            egui::Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.0),
            color,
        );
        if ui.interact(cell, ui.scope_id().with(("tab", i)), Sense::click()).clicked() {
            if target != Screen::Player {
                app.go(target);
            } else if app.current().is_some() {
                app.go(Screen::Player);
            } else {
                app.toast(tr("Nothing playing"));
            }
        }
    }
}
