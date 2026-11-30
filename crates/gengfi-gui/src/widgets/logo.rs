//! The app logo: the Geng-fi ghost mascot (vector).

use crate::theme::logo;
use egui::{Rect, Ui};

/// Paints the mascot fitted in `rect`.
pub fn paint(ui: &Ui, rect: Rect) {
    logo::paint(ui.painter(), rect);
}
