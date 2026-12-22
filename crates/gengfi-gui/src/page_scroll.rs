//! Where a page is scrolled when it opens: at its top, or where it was when
//! coming back to it, as soon as its content is there again.

use egui::{ScrollArea, Ui};
use std::time::{Duration, Instant};

/// Stop holding a page to its old place after this long: its content changed.
const GIVE_UP: Duration = Duration::from_secs(10);

/// The place the page on screen is on its way to.
#[derive(Debug, Default)]
pub struct PageScroll {
    target: Option<Target>,
}

#[derive(Clone, Copy, Debug)]
struct Target {
    offset: f32,
    since: Instant,
    /// Part of the content is there: the user can scroll it.
    scrollable: bool,
}

impl PageScroll {
    /// A page just opened: take it `offset` points down (0: its top).
    pub fn go_to(&mut self, offset: f32, now: Instant) {
        self.target = Some(Target { offset, since: now, scrollable: false });
    }

    /// Shows the page in `area`. Returns how far down it is, to come back to
    /// it later, or `None` while it is still on its way.
    pub fn show(&mut self, ui: &mut Ui, mut area: ScrollArea, now: Instant, add: impl FnOnce(&mut Ui)) -> Option<f32> {
        // The user's own moves win, once there is something to move.
        self.target = self
            .target
            .filter(|t| now.saturating_duration_since(t.since) <= GIVE_UP && !(t.scrollable && user_moves(ui)));
        if let Some(t) = self.target {
            area = area.vertical_scroll_offset(t.offset);
        }
        let out = area.show(ui, add);
        let reach = (out.content_size.y - out.inner_rect.height()).max(0.0);
        if let Some(t) = self.target.as_mut().filter(|t| t.offset > reach + 1.0) {
            t.scrollable = reach > 0.0;
            return None;
        }
        self.target = None;
        Some(out.state.clamped_offset().y)
    }
}

/// The user scrolls, clicks or types: a page on its way must not fight them.
fn user_moves(ui: &Ui) -> bool {
    ui.input(|i| {
        i.smooth_scroll_delta().y != 0.0
            || i.pointer.primary_pressed()
            || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, vec2};

    /// One frame of a 400-point-high window showing a page `height` points long.
    fn frame(
        ctx: &egui::Context,
        page: &mut PageScroll,
        height: f32,
        now: Instant,
        events: Vec<egui::Event>,
    ) -> Option<f32> {
        let mut at = None;
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 400.0));
        let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let area = ScrollArea::vertical().id_salt("page").auto_shrink([false, false]);
            at = page.show(ui, area, now, |ui| {
                ui.allocate_space(vec2(100.0, height));
            });
        });
        out.textures_delta.clear();
        at
    }

    fn wheel(dy: f32) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(egui::pos2(50.0, 200.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, dy),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    #[test]
    fn a_page_goes_back_to_its_place() {
        let (ctx, now) = (egui::Context::default(), Instant::now());
        let mut page = PageScroll::default();
        page.go_to(600.0, now);
        assert_eq!(frame(&ctx, &mut page, 3000.0, now, vec![]), Some(600.0));
        assert_eq!(frame(&ctx, &mut page, 3000.0, now, vec![]), Some(600.0), "and stays there");
        page.go_to(0.0, now);
        assert_eq!(frame(&ctx, &mut page, 3000.0, now, vec![]), Some(0.0), "another page opens at its top");
    }

    #[test]
    fn it_waits_for_the_content() {
        let (ctx, now) = (egui::Context::default(), Instant::now());
        let mut page = PageScroll::default();
        page.go_to(600.0, now);
        // A spinner first: nothing to scroll yet.
        assert_eq!(frame(&ctx, &mut page, 80.0, now, vec![]), None);
        // An impatient wheel on the spinner does not make it forget the place
        // (the end of the wheel's glide moves the page a little from there).
        assert_eq!(frame(&ctx, &mut page, 80.0, now, wheel(-50.0)), None);
        let at = frame(&ctx, &mut page, 3000.0, now, vec![]);
        assert!(at.is_some_and(|y| (600.0..=650.0).contains(&y)), "{at:?}");
    }

    #[test]
    fn the_user_wins() {
        let (ctx, now) = (egui::Context::default(), Instant::now());
        let mut page = PageScroll::default();
        page.go_to(600.0, now);
        // The page came back shorter than it was: held at its end...
        assert_eq!(frame(&ctx, &mut page, 700.0, now, vec![]), None);
        // ... until the user scrolls.
        let at = frame(&ctx, &mut page, 700.0, now, wheel(100.0));
        assert!(at.is_some_and(|y| y <= 300.0), "{at:?}");
        let at = frame(&ctx, &mut page, 3000.0, now, vec![]);
        assert!(at.is_some_and(|y| y <= 300.0), "no jump when the rest arrives: {at:?}");
    }

    #[test]
    fn it_gives_up_in_the_end() {
        let (ctx, now) = (egui::Context::default(), Instant::now());
        let mut page = PageScroll::default();
        page.go_to(600.0, now);
        assert_eq!(frame(&ctx, &mut page, 700.0, now, vec![]), None);
        let later = now + GIVE_UP + Duration::from_millis(1);
        assert_eq!(frame(&ctx, &mut page, 700.0, later, vec![]), Some(300.0));
    }
}
