//! Icons drawn with shapes (no icon font needed), crisp at any size.

use egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Next,
    Previous,
    Home,
    Search,
    Library,
    Car,
    Settings,
    Back,
    Down,
    Close,
    Heart,
    Shuffle,
    Repeat,
    RepeatOne,
}

pub fn paint(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height());
    let u = s / 24.0; // drawn on a 24-unit grid
    let at = |x: f32, y: f32| pos2(c.x + (x - 12.0) * u, c.y + (y - 12.0) * u);
    let line = Stroke::new((2.0 * u).max(1.5), color);
    match icon {
        Icon::Play => {
            p.add(Shape::convex_polygon(vec![at(7.0, 4.5), at(19.5, 12.0), at(7.0, 19.5)], color, Stroke::NONE));
        }
        Icon::Pause => {
            p.rect_filled(Rect::from_min_max(at(6.0, 4.5), at(10.0, 19.5)), 1.5 * u, color);
            p.rect_filled(Rect::from_min_max(at(14.0, 4.5), at(18.0, 19.5)), 1.5 * u, color);
        }
        Icon::Next | Icon::Previous => {
            let f = if icon == Icon::Next { 1.0 } else { -1.0 };
            let x = |v: f32| 12.0 + (v - 12.0) * f;
            p.add(Shape::convex_polygon(
                vec![at(x(5.0), 5.0), at(x(16.0), 12.0), at(x(5.0), 19.0)],
                color,
                Stroke::NONE,
            ));
            let bar = Rect::from_two_pos(at(x(16.5), 5.0), at(x(19.0), 19.0));
            p.rect_filled(bar, u, color);
        }
        Icon::Home => {
            p.add(Shape::line(vec![at(3.5, 11.0), at(12.0, 3.5), at(20.5, 11.0)], line));
            p.add(Shape::line(vec![at(6.0, 9.5), at(6.0, 20.0), at(18.0, 20.0), at(18.0, 9.5)], line));
        }
        Icon::Search => {
            p.circle_stroke(at(10.5, 10.5), 6.0 * u, line);
            p.line_segment([at(15.0, 15.0), at(20.5, 20.5)], line);
        }
        Icon::Library => {
            for x in [5.0, 9.5] {
                p.line_segment([at(x, 4.0), at(x, 20.0)], line);
            }
            p.line_segment([at(14.0, 4.5), at(19.5, 19.5)], line);
        }
        Icon::Car => {
            p.add(Shape::line(
                vec![
                    at(3.0, 16.5),
                    at(3.0, 12.0),
                    at(6.0, 6.0),
                    at(18.0, 6.0),
                    at(21.0, 12.0),
                    at(21.0, 16.5),
                    at(3.0, 16.5),
                ],
                line,
            ));
            p.line_segment([at(3.5, 12.0), at(20.5, 12.0)], line);
            p.circle_filled(at(7.0, 18.5), 2.2 * u, color);
            p.circle_filled(at(17.0, 18.5), 2.2 * u, color);
        }
        Icon::Settings => {
            p.circle_stroke(c, 3.2 * u, line);
            for i in 0..8 {
                let a = i as f32 / 8.0 * TAU;
                let d = vec2(a.cos(), a.sin());
                p.line_segment([c + d * 6.5 * u, c + d * 9.5 * u], Stroke::new(2.6 * u, color));
            }
            p.circle_stroke(c, 7.0 * u, line);
        }
        Icon::Back => {
            p.add(Shape::line(vec![at(15.0, 4.5), at(7.5, 12.0), at(15.0, 19.5)], line));
        }
        Icon::Down => {
            p.add(Shape::line(vec![at(4.5, 8.5), at(12.0, 16.0), at(19.5, 8.5)], line));
        }
        Icon::Close => {
            p.line_segment([at(5.5, 5.5), at(18.5, 18.5)], line);
            p.line_segment([at(18.5, 5.5), at(5.5, 18.5)], line);
        }
        Icon::Heart => {
            let pts: Vec<Pos2> = (0..=48)
                .map(|i| {
                    let t = i as f32 / 48.0 * TAU;
                    let x = 16.0 * t.sin().powi(3);
                    let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
                    at(12.0 + x * 0.52, 11.5 - y * 0.52)
                })
                .collect();
            p.add(Shape::closed_line(pts, line));
        }
        Icon::Shuffle => {
            p.add(Shape::line(vec![at(3.5, 7.0), at(8.0, 7.0), at(15.5, 17.0), at(20.0, 17.0)], line));
            p.add(Shape::line(vec![at(3.5, 17.0), at(8.0, 17.0), at(15.5, 7.0), at(20.0, 7.0)], line));
            p.add(Shape::line(vec![at(17.5, 4.5), at(20.5, 7.0), at(17.5, 9.5)], line));
            p.add(Shape::line(vec![at(17.5, 14.5), at(20.5, 17.0), at(17.5, 19.5)], line));
        }
        Icon::Repeat | Icon::RepeatOne => {
            p.add(Shape::line(vec![at(4.0, 13.0), at(4.0, 7.5), at(19.0, 7.5)], line));
            p.add(Shape::line(vec![at(16.5, 5.0), at(19.5, 7.5), at(16.5, 10.0)], line));
            p.add(Shape::line(vec![at(20.0, 11.0), at(20.0, 16.5), at(5.0, 16.5)], line));
            p.add(Shape::line(vec![at(7.5, 14.0), at(4.5, 16.5), at(7.5, 19.0)], line));
            if icon == Icon::RepeatOne {
                p.text(at(12.0, 12.0), egui::Align2::CENTER_CENTER, "1", egui::FontId::proportional(8.5 * u), color);
            }
        }
    }
}
