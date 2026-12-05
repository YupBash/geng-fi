//! Play queue: right-side panel and full page. Rows can be reordered by drag
//! and drop (grip handle) or with the up/down buttons, removed and jumped to.

use crate::i18n::tr;
use crate::net::{Msg, Net};
use crate::state::Loadable;
use crate::theme::{self, Icon, palette};
use crate::views::Cx;
use crate::widgets::{art, buttons, common, eq};
use egui::{Align, CornerRadius, CursorIcon, Layout, Rect, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use gengfi_model::{Command, QueueSnapshot};

const ROW: f32 = 54.0;

/// Queue listing mirrored from the daemon (fetched only while visible).
#[derive(Debug, Default)]
pub struct QueueView {
    pub data: Loadable<QueueSnapshot>,
    requested_version: Option<u64>,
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
                    self.data = Loadable::Failed(e.message);
                }
            }
        }
    }

    /// Draws the queue (panel or page). `compact` hides the up/down buttons until hover.
    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx<'_>, compact: bool) {
        let autoplay = cx.player.snapshot.autoplay;
        ui.horizontal(|ui| {
            let size = if compact { theme::size::SECTION } else { theme::size::PAGE_TITLE };
            ui.label(egui::RichText::new(tr("Queue")).font(theme::display(size)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let has_items = self.data.ready().is_some_and(|q| !q.items.is_empty());
                let clear = ui.add_enabled_ui(has_items, |ui| buttons::pill_button(ui, None, tr("Clear"), false)).inner;
                if clear.on_hover_text(tr("Remove everything except the current track")).clicked() {
                    cx.command(Command::ClearQueue { keep_current: true });
                }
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
                let can_shuffle = self.data.ready().is_some_and(|q| q.items.len() > 2);
                let shuffle =
                    ui.add_enabled_ui(can_shuffle, |ui| buttons::pill_button(ui, None, tr("Shuffle"), false)).inner;
                if shuffle.on_hover_text(tr("Shuffle the upcoming tracks once")).clicked() {
                    cx.command(Command::ShuffleQueue);
                }
            });
        });
        let Some(queue) = self.data.ready() else {
            match &self.data {
                Loadable::Failed(e) => {
                    if common::error_state(ui, e) {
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
        // Highlight by entry id: survives reorders before the listing is refreshed.
        let current_id = cx.player.snapshot.current.as_ref().map(|i| i.id);
        ui.label(egui::RichText::new(crate::format::count(count as u64, "track", "tracks")).color(palette::text_dim()));
        ui.add_space(6.0);
        let items = &queue.items;
        // `show_rows` adds the item spacing to the row height: keep both in sync.
        ui.spacing_mut().item_spacing.y = 2.0;
        egui::ScrollArea::vertical().id_salt(("queue", compact)).auto_shrink([false, false]).show_rows(
            ui,
            ROW - 2.0,
            count,
            |ui, range| {
                for index in range {
                    let Some(item) = items.get(index) else {
                        continue;
                    };
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), ROW - 2.0), Sense::click());
                    let is_current = current_id == Some(item.id);
                    let dragging = egui::DragAndDrop::has_payload_of_type::<DragItem>(ui.ctx());
                    let hovered = response.hovered() || (response.contains_pointer() && !dragging);
                    // Hairline-separated rows; fills only in the Dark theme.
                    let p = palette::current();
                    if !p.is_true_black() && (is_current || hovered) {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(8),
                            if is_current { p.active } else { p.hover },
                        );
                    }
                    ui.painter().hline(
                        rect.shrink2(vec2(4.0, 0.0)).x_range(),
                        rect.bottom() + 0.5,
                        Stroke::new(1.0, p.hairline),
                    );
                    if let Some(drag) = response.dnd_release_payload::<DragItem>() {
                        if drag.0 != item.id {
                            cx.command(Command::MoveInQueue { item_id: drag.0, to_index: index });
                        }
                    } else if dragging && response.contains_pointer() {
                        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(2.0, palette::accent()));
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

                    let art_rect =
                        Rect::from_min_size(pos2(grip.right() + 2.0, rect.center().y - 20.0), vec2(40.0, 40.0));
                    art::paint(ui, cx.art, art_rect, &item.track.thumbnails, 4, &item.track.title);
                    if is_current {
                        ui.painter().rect_filled(art_rect, CornerRadius::same(4), egui::Color32::from_black_alpha(150));
                        let eq_rect = Rect::from_center_size(art_rect.center(), vec2(12.0, 11.0));
                        eq::show(ui, eq_rect, p.accent, cx.player.is_playing() && cx.visible);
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
                    response.on_hover_text_at_pointer(tr("Double-click to play")).context_menu(|ui| {
                        if ui.button(tr("Play now")).clicked() {
                            cx.command(Command::PlayQueueItem { item_id: item.id });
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
            },
        );
    }
}
