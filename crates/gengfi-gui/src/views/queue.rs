//! Play queue: right-side panel and full page. Rows can be reordered by drag
//! and drop (grip handle) or with the up/down buttons, removed and jumped to.

use crate::i18n::tr;
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::{Cx, Intent};
use crate::widgets::{art, buttons, common, eq};
use egui::{Align, CornerRadius, CursorIcon, Layout, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use gengfi_model::{Command, EnqueuePosition, QueueItem, QueueSnapshot, Track};

const ROW: f32 = 54.0;

/// Queue listing mirrored from the daemon (fetched only while visible).
#[derive(Debug, Default)]
pub struct QueueView {
    pub data: Loadable<QueueSnapshot>,
    requested_version: Option<u64>,
    /// In the page and in the side panel.
    places: [Place; 2],
}

/// Where a list of the queue is, relative to the current song.
#[derive(Clone, Copy, Debug, Default)]
struct Place {
    /// Frame it was last drawn in.
    frame: Option<u64>,
    song: Option<u64>,
    /// The list goes along with the music, until the user scrolls away.
    follows: bool,
}

/// `to_index` of the `MoveInQueue` sent when the row at `from` is dropped in
/// the gap `gap` (0 = above the first row, `len` = below the last one), where
/// the insertion line is drawn. `None` when the row would not move.
fn drop_target(from: usize, gap: usize) -> Option<usize> {
    // The row leaves its place first: gaps below it shift up by one.
    let to = if gap > from { gap - 1 } else { gap };
    (to != from).then_some(to)
}

/// `to_index` that makes the row at `from` play right after the current one
/// (`current` = index of the current row). `None` when it already does.
fn play_next_target(from: usize, current: Option<usize>) -> Option<usize> {
    match current {
        Some(cur) if from == cur => None,
        Some(cur) => drop_target(from, cur + 1),
        None => drop_target(from, 0),
    }
}

/// Commands that put back what `ClearQueue { keep_current: true }` removes
/// from `items` (`current` = index of the current row), in the same order:
/// everything is added after the current track, which then moves back below
/// the tracks that came before it. `None` when the clear removes nothing.
fn undo_clear(items: &[QueueItem], current: Option<usize>) -> Option<Vec<Command>> {
    let current = current.filter(|&i| i < items.len());
    let (before, after) = match current {
        Some(i) => (&items[..i], &items[i + 1..]),
        None => (items, &items[items.len()..]),
    };
    let tracks: Vec<Track> = before.iter().chain(after).map(|i| i.track.clone()).collect();
    if tracks.is_empty() {
        return None;
    }
    let mut commands = vec![Command::Enqueue { tracks, position: EnqueuePosition::End }];
    if let Some(i) = current
        && !before.is_empty()
    {
        commands.push(Command::MoveInQueue { item_id: items[i].id, to_index: before.len() });
    }
    Some(commands)
}

/// Index of the current row: the player's current entry, or the listing's.
fn current_row(queue: &QueueSnapshot, current_id: Option<u64>) -> Option<usize> {
    match current_id {
        Some(id) => queue.items.iter().position(|i| i.id == id),
        None => queue.current_index,
    }
}

/// Payload of a queue drag: the dragged item id.
#[derive(Clone, Copy, Debug)]
struct DragItem(u64);

impl QueueView {
    /// Fetches the queue once per daemon queue version (failures wait for a retry).
    pub fn ensure(&mut self, net: &Net, version: u64) {
        if self.requested_version == Some(version) {
            return;
        }
        self.requested_version = Some(version);
        if self.data.ready().is_none() {
            self.data = Loadable::Loading;
        }
        net.fetch(|c| Msg::Queue(c.queue()));
    }

    /// Forces a reload on the next [`Self::ensure`].
    pub fn invalidate(&mut self) {
        self.requested_version = None;
    }

    /// Applies a fetched listing.
    pub fn apply(&mut self, result: gengfi_model::Result<QueueSnapshot>) {
        match result {
            Ok(q) => self.data = Loadable::Ready(q),
            Err(e) => {
                if self.data.ready().is_none() {
                    self.data = Loadable::Failed(e);
                }
            }
        }
    }

    /// Draws the queue (panel or page). `compact` hides the up/down buttons until hover.
    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, compact: bool) {
        let autoplay = cx.player.snapshot.autoplay;
        // Highlight by entry id: survives reorders before the listing is refreshed.
        let current_id = cx.player.snapshot.current.as_ref().map(|i| i.id);
        let size = if compact { theme::size::SECTION } else { theme::size::PAGE_TITLE };
        if compact {
            // The side panel is too narrow for the title and the buttons on one line.
            ui.label(theme::title(tr("Queue"), size));
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            if !compact {
                ui.label(theme::title(tr("Queue"), size));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let undo = self.data.ready().and_then(|q| undo_clear(&q.items, current_row(q, current_id)));
                let clear = ui
                    .add_enabled_ui(undo.is_some(), |ui| buttons::pill_button(ui, None, tr("Clear upcoming"), false))
                    .inner;
                if clear.on_hover_text(tr("Remove everything except the current track")).clicked()
                    && let Some(undo) = undo
                {
                    cx.command(Command::ClearQueue { keep_current: true });
                    cx.emit(Intent::UndoToast { text: tr("Queue cleared").to_owned(), undo });
                }
                let can_shuffle = self.data.ready().is_some_and(|q| q.items.len() > 2);
                let shuffle =
                    ui.add_enabled_ui(can_shuffle, |ui| buttons::pill_button(ui, None, tr("Shuffle"), false)).inner;
                if shuffle.on_hover_text(tr("Shuffle the upcoming tracks once")).clicked() {
                    cx.command(Command::ShuffleQueue);
                }
                // Laid out right to left: the radio toggle ends up first.
                if buttons::icon_toggle(
                    ui,
                    Icon::Radio,
                    14.0,
                    autoplay,
                    tr("Autoplay similar tracks when the queue ends"),
                )
                .clicked()
                {
                    cx.command(Command::SetAutoplay { enabled: !autoplay });
                }
            });
        });
        let Some(queue) = self.data.ready() else {
            match &self.data {
                Loadable::Failed(e) => {
                    if common::error_state(ui, cx, e) {
                        self.invalidate();
                    }
                }
                _ => common::loading(ui, tr("Loading the queue…")),
            }
            return;
        };
        if queue.items.is_empty() {
            if common::empty_state_action(
                ui,
                Icon::Queue,
                tr("The queue is empty"),
                tr("Play something or add tracks with \"Add to queue\"."),
                tr("Search for music"),
            ) {
                cx.navigate(crate::nav::Route::Search);
            }
            return;
        }
        let count = queue.items.len();
        let current_index = current_row(queue, current_id);
        ui.label(
            egui::RichText::new(crate::format::count(count as u64, tr("track"), tr("tracks")))
                .color(palette::text_dim()),
        );
        ui.add_space(6.0);
        let items = &queue.items;
        // The song before the current one stays in sight.
        let top_row = current_index.map(|i| i.saturating_sub(1));
        let frame = ui.ctx().cumulative_frame_nr();
        let place = &mut self.places[usize::from(compact)];
        let next_song = place.song != current_id;
        let new_queue = next_song && place.song.is_some_and(|song| items.iter().all(|i| i.id != song));
        let opened = place.frame.is_none_or(|last| last + 1 < frame) || new_queue;
        place.frame = Some(frame);
        // The listing comes after the change of song.
        if current_index.is_some() {
            place.song = current_id;
        }
        let mut area = egui::ScrollArea::vertical().id_salt(("queue", compact)).auto_shrink([false, false]);
        if let Some(row) = top_row.filter(|_| opened) {
            area = area.vertical_scroll_offset(row as f32 * ROW);
        }
        // Read first: the list takes the wheel's movement.
        let moving = ui.input(|i| i.smooth_scroll_delta().y != 0.0 || i.pointer.primary_down());
        // `show_rows` adds the item spacing to the row height: keep both in sync.
        ui.spacing_mut().item_spacing.y = 2.0;
        let shown = area.show_rows(ui, ROW - 2.0, count, |ui, range| {
            if let Some(row) = top_row.filter(|_| next_song && !opened && place.follows) {
                let y = ui.max_rect().top() + (row as f32 - range.start as f32) * ROW;
                let row = Rect::from_min_size(pos2(ui.max_rect().left(), y), vec2(1.0, ROW));
                ui.scroll_to_rect(row, Some(Align::Min));
            }
            for index in range {
                let Some(item) = items.get(index) else {
                    continue;
                };
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW - 2.0), Sense::click());
                let is_current = current_id == Some(item.id);
                let dragging = egui::DragAndDrop::has_payload_of_type::<DragItem>(ui.ctx());
                let hovered = response.hovered() || (response.contains_pointer() && !dragging);
                // Hairline-separated rows; fills only in the Dark theme.
                let p = palette::current();
                if !p.is_true_black() && (is_current || hovered) {
                    ui.painter().rect_filled(rect, CornerRadius::same(8), if is_current { p.active } else { p.hover });
                }
                ui.painter().hline(
                    rect.shrink2(vec2(4.0, 0.0)).x_range(),
                    rect.bottom() + 0.5,
                    Stroke::new(1.0, p.hairline),
                );
                // Dropping on the upper half inserts above the row, on the lower half below it.
                let pointer_y = ui.ctx().pointer_latest_pos().map_or(rect.center().y, |p| p.y);
                let gap = if pointer_y < rect.center().y { index } else { index + 1 };
                if let Some(drag) = response.dnd_release_payload::<DragItem>() {
                    let from = items.iter().position(|i| i.id == drag.0);
                    if let Some(to_index) = from.and_then(|from| drop_target(from, gap)) {
                        cx.command(Command::MoveInQueue { item_id: drag.0, to_index });
                    }
                } else if dragging && response.contains_pointer() {
                    let y = if gap == index { rect.top() } else { rect.bottom() + 1.0 };
                    ui.painter().hline(rect.x_range(), y, Stroke::new(2.0, palette::accent()));
                }

                // Grip handle (drag source).
                let grip = Rect::from_min_size(pos2(rect.left(), rect.top()), vec2(18.0, rect.height()));
                let grip_response = ui.interact(grip, response.id.with("grip"), Sense::drag());
                if hovered || grip_response.dragged() {
                    common::paint_icon(ui, grip.center(), Icon::More, 11.0, palette::text_faint());
                }
                if grip_response.drag_started() {
                    grip_response.dnd_set_drag_payload(DragItem(item.id));
                }
                grip_response.on_hover_and_drag_cursor(CursorIcon::Grab);

                let art_rect = Rect::from_min_size(pos2(grip.right() + 2.0, rect.center().y - 20.0), vec2(40.0, 40.0));
                art::paint(ui, cx.art, art_rect, &item.track.thumbnails, 4, &item.track.title);
                if is_current {
                    ui.painter().rect_filled(art_rect, CornerRadius::same(4), egui::Color32::from_black_alpha(150));
                    let eq_rect = Rect::from_center_size(art_rect.center(), vec2(12.0, 11.0));
                    eq::show(ui, eq_rect, p.accent, cx.player.is_playing() && cx.visible);
                } else if hovered {
                    // One click on the cover plays the row.
                    let art_response = ui.interact(art_rect, response.id.with("play"), Sense::click());
                    let shade = if art_response.hovered() { 190 } else { 140 };
                    ui.painter().rect_filled(art_rect, CornerRadius::same(4), egui::Color32::from_black_alpha(shade));
                    common::paint_icon(ui, art_rect.center(), Icon::Play, 14.0, p.text);
                    if art_response.on_hover_text(tr("Play")).clicked() {
                        cx.command(Command::PlayQueueItem { item_id: item.id });
                    }
                }

                let buttons_w = if hovered || !compact { 96.0 } else { 0.0 };
                let text_left = art_rect.right() + 10.0;
                let text_w = (rect.right() - buttons_w - 8.0 - text_left).max(20.0);
                let color = if is_current {
                    p.accent
                } else if hovered {
                    p.text
                } else {
                    crate::color::lerp(p.text_dim, p.text, 0.85)
                };
                common::paint_elided(
                    ui,
                    pos2(text_left, rect.center().y - 9.0),
                    &item.track.title,
                    theme::regular(14.0),
                    color,
                    text_w,
                );
                let sub = crate::format::track_subtitle(&item.track);
                let caption = theme::regular(theme::size::CAPTION + 0.5);
                common::paint_elided(ui, pos2(text_left, rect.center().y + 9.0), &sub, caption, p.text_dim, text_w);

                if buttons_w > 0.0 {
                    let bar = Rect::from_min_max(pos2(rect.right() - buttons_w, rect.top()), rect.max);
                    let mut child =
                        ui.new_child(UiBuilder::new().max_rect(bar).layout(Layout::right_to_left(Align::Center)));
                    child.spacing_mut().item_spacing.x = 0.0;
                    if buttons::icon_button(&mut child, Icon::Close, 11.0, tr("Remove")).clicked() {
                        cx.command(Command::RemoveFromQueue { item_id: item.id });
                    }
                    child.add_enabled_ui(index + 1 < count, |ui| {
                        if buttons::icon_button(ui, Icon::Down, 11.0, tr("Move down")).clicked() {
                            cx.command(Command::MoveInQueue { item_id: item.id, to_index: index + 1 });
                        }
                    });
                    child.add_enabled_ui(index > 0, |ui| {
                        if buttons::icon_button(ui, Icon::Up, 11.0, tr("Move up")).clicked() {
                            cx.command(Command::MoveInQueue { item_id: item.id, to_index: index - 1 });
                        }
                    });
                }
                if response.double_clicked() || (response.clicked() && compact) {
                    cx.command(Command::PlayQueueItem { item_id: item.id });
                }
                response.context_menu(|ui| {
                    if ui.button(tr("Play now")).clicked() {
                        cx.command(Command::PlayQueueItem { item_id: item.id });
                    }
                    let next = play_next_target(index, current_index);
                    if ui.add_enabled(next.is_some(), egui::Button::new(tr("Play next"))).clicked()
                        && let Some(to_index) = next
                    {
                        cx.command(Command::MoveInQueue { item_id: item.id, to_index });
                    }
                    let last = count - 1;
                    if ui.add_enabled(index < last, egui::Button::new(tr("Move to end"))).clicked() {
                        cx.command(Command::MoveInQueue { item_id: item.id, to_index: last });
                    }
                    if ui.button(tr("Remove from queue")).clicked() {
                        cx.command(Command::RemoveFromQueue { item_id: item.id });
                    }
                    if ui.button(tr("Start radio")).clicked() {
                        cx.command(Command::StartRadio { video_id: item.track.video_id.clone() });
                    }
                    ui.separator();
                    crate::widgets::tracks::block_menu_items(ui, cx, &item.track);
                });
            }
        });
        if let Some(row) = current_index {
            let y = (row as f32 + 0.5) * ROW - shown.state.clamped_offset().y;
            if (0.0..shown.inner_rect.height()).contains(&y) {
                place.follows = true;
            } else if moving && ui.rect_contains_pointer(shown.inner_rect) {
                place.follows = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_lands_where_the_line_is() {
        // Gaps: 0 = above the first row, 5 = below the last of 5 rows.
        assert_eq!(drop_target(1, 3), Some(2), "moving down: the line is above row 3, so the row ends up at 2");
        assert_eq!(drop_target(1, 5), Some(4), "below the last row");
        assert_eq!(drop_target(3, 0), Some(0), "moving up to the top");
        assert_eq!(drop_target(3, 1), Some(1));
        assert_eq!(drop_target(2, 2), None, "the gap just above itself");
        assert_eq!(drop_target(2, 3), None, "the gap just below itself");
    }

    #[test]
    fn play_next_moves_right_after_the_current_row() {
        assert_eq!(play_next_target(5, Some(1)), Some(2), "from below");
        assert_eq!(play_next_target(0, Some(3)), Some(3), "from above: the current row moves up");
        assert_eq!(play_next_target(2, Some(1)), None, "already next");
        assert_eq!(play_next_target(1, Some(1)), None, "the current row itself");
        assert_eq!(play_next_target(4, None), Some(0), "no current track: to the top");
        assert_eq!(play_next_target(0, None), None);
    }

    fn item(id: u64) -> QueueItem {
        QueueItem { id, track: Track { video_id: format!("v{id}").into(), ..Default::default() }, origin: None }
    }

    fn videos(command: &Command) -> Vec<String> {
        match command {
            Command::Enqueue { tracks, position: EnqueuePosition::End } => {
                tracks.iter().map(|t| t.video_id.as_str().to_owned()).collect()
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn undo_clear_restores_the_order() {
        let items: Vec<QueueItem> = (1..=5).map(item).collect();
        // Current = 3rd row: 1, 2 before it, 4, 5 after it.
        let undo = undo_clear(&items, Some(2)).expect("something is cleared");
        assert_eq!(undo.len(), 2);
        assert_eq!(videos(&undo[0]), ["v1", "v2", "v4", "v5"]);
        match &undo[1] {
            Command::MoveInQueue { item_id: 3, to_index: 2 } => {}
            other => panic!("unexpected {other:?}"),
        }
        // Current first: no move needed.
        let undo = undo_clear(&items, Some(0)).unwrap();
        assert_eq!(undo.len(), 1);
        assert_eq!(videos(&undo[0]), ["v2", "v3", "v4", "v5"]);
        // No current track: everything goes back.
        let undo = undo_clear(&items, None).unwrap();
        assert_eq!(videos(&undo[0]), ["v1", "v2", "v3", "v4", "v5"]);
        // Only the current track: nothing to clear.
        assert!(undo_clear(&items[..1], Some(0)).is_none());
        assert!(undo_clear(&[], None).is_none());
    }

    fn songs(ids: std::ops::RangeInclusive<u64>) -> Loadable<QueueSnapshot> {
        let mut items: Vec<QueueItem> = ids.map(item).collect();
        items.iter_mut().for_each(|i| i.track.title = format!("Song {}", i.id));
        Loadable::Ready(QueueSnapshot { items, ..Default::default() })
    }

    /// The side panel with 100 songs in the queue, `current` being played.
    fn panel(current: u64) -> (crate::testing::Stage, QueueView) {
        let mut stage = crate::testing::Stage::new(vec2(340.0, 600.0));
        stage.player.snapshot.current = Some(item(current));
        (stage, QueueView { data: songs(1..=100), ..Default::default() })
    }

    #[test]
    fn a_new_queue_shows_its_current_song() {
        let (mut stage, mut view) = panel(60);
        stage.frame(vec![], &mut |ui, cx| view.show(ui, cx, true));
        // The song changes first, its queue is read a moment later.
        stage.player.snapshot.current = Some(item(203));
        stage.wait(300, &mut |ui, cx| view.show(ui, cx, true));
        view.data = songs(201..=280);
        stage.wait(300, &mut |ui, cx| view.show(ui, cx, true));
        assert!(stage.reads("Song 203") && stage.reads("Song 202"), "{:?}", stage.texts);
    }

    #[test]
    fn the_queue_opens_at_the_current_song() {
        let (mut stage, mut view) = panel(60);
        stage.frame(vec![], &mut |ui, cx| view.show(ui, cx, true));
        assert!(stage.reads("Song 60"), "{:?}", stage.texts);
        assert!(stage.reads("Song 59"), "the song before stays in sight");
        assert!(stage.reads("Song 65"), "and the next ones");
        // Closed, then opened again later.
        for (current, wanted) in [(61, "Song 61"), (3, "Song 3")] {
            stage.wait(500, &mut |_, _| {});
            stage.player.snapshot.current = Some(item(current));
            stage.frame(vec![], &mut |ui, cx| view.show(ui, cx, true));
            assert!(stage.reads(wanted), "{wanted}: {:?}", stage.texts);
        }
    }

    #[test]
    fn the_queue_follows_the_music_unless_the_user_looks_elsewhere() {
        let (mut stage, mut view) = panel(20);
        let mut draw = |ui: &mut Ui, cx: &mut Cx<'_>| view.show(ui, cx, true);
        stage.frame(vec![], &mut draw);
        for next in 21..=40 {
            stage.player.snapshot.current = Some(item(next));
            stage.wait(1_000, &mut draw);
            let (now, after) = (format!("Song {next}"), format!("Song {}", next + 4));
            assert!(stage.reads(&now) && stage.reads(&after), "{now}: {:?}", stage.texts);
        }
        // Far down the list to choose a song: the next one doesn't bring it back.
        stage.wheel(pos2(150.0, 400.0), -1_500.0, &mut draw);
        stage.wait(1_000, &mut draw);
        assert!(!stage.reads("Song 40") && stage.reads("Song 70"), "{:?}", stage.texts);
        stage.player.snapshot.current = Some(item(41));
        stage.wait(1_000, &mut draw);
        assert!(!stage.reads("Song 41") && stage.reads("Song 70"), "{:?}", stage.texts);
        // Back at the current song, it's followed again.
        stage.wheel(pos2(150.0, 400.0), 1_500.0, &mut draw);
        stage.wait(1_000, &mut draw);
        assert!(stage.reads("Song 41"), "{:?}", stage.texts);
        stage.player.snapshot.current = Some(item(60));
        stage.wait(1_000, &mut draw);
        assert!(stage.reads("Song 60"), "{:?}", stage.texts);
    }

    #[test]
    fn current_row_prefers_the_player() {
        let queue = QueueSnapshot { items: (1..=3).map(item).collect(), current_index: Some(0), ..Default::default() };
        assert_eq!(current_row(&queue, Some(3)), Some(2));
        assert_eq!(current_row(&queue, Some(9)), None);
        assert_eq!(current_row(&queue, None), Some(0));
    }
}
