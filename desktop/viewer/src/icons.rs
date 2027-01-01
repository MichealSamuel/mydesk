//! Line icons in the Lucide style (24-unit grid, 2-unit stroke), painted with
//! egui shapes so the app needs no icon font and uses no emoji.

use eframe::egui::{vec2, Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Pencil,
    Refresh,
    Plus,
    More,
    ChevronLeft,
    ChevronDown,
    Folder,
    Fullscreen,
    StopSquare,
    Circle,
    Square,
    Keyboard,
    Check,
    Hand,
    Download,
    Close,
    Wifi,
    Lock,
    Pause,
    Play,
    ChevronRight,
    /// Open the phone browser in the large view.
    Expand,
    /// Back from the large view.
    Collapse,
    Image,
    Film,
    Music,
    File,
}

/// Maps the 24-unit icon grid into `rect`.
struct Grid {
    origin: Pos2,
    k: f32,
}

impl Grid {
    fn p(&self, x: f32, y: f32) -> Pos2 {
        self.origin + vec2(x, y) * self.k
    }
    fn pts(&self, xy: &[(f32, f32)]) -> Vec<Pos2> {
        xy.iter().map(|&(x, y)| self.p(x, y)).collect()
    }
    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(self.p(x, y), vec2(w, h) * self.k)
    }
}

fn arc(g: &Grid, cx: f32, cy: f32, r: f32, from_deg: f32, to_deg: f32) -> Vec<Pos2> {
    let steps = 24;
    (0..=steps)
        .map(|i| {
            let a = (from_deg + (to_deg - from_deg) * i as f32 / steps as f32).to_radians();
            g.p(cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

/// Paint `icon` into the square `rect` (its width sets the scale).
pub fn paint(painter: &Painter, icon: Icon, rect: Rect, color: Color32) {
    let side = rect.width().min(rect.height());
    let g = Grid { origin: rect.center() - vec2(side, side) / 2.0, k: side / 24.0 };
    let w = (2.0 * g.k).max(1.3);
    let s = Stroke::new(w, color);
    let line = |xy: &[(f32, f32)]| painter.add(Shape::line(g.pts(xy), s));
    let rrect = |x, y, wd, h, r: f32| {
        painter.rect_stroke(g.rect(x, y, wd, h), CornerRadius::same((r * g.k).round() as u8), s, StrokeKind::Middle)
    };
    let dot = |x, y, r: f32| painter.circle_filled(g.p(x, y), r * g.k, color);
    match icon {
        Icon::Pencil => {
            line(&[(12.0, 20.0), (21.0, 20.0)]);
            line(&[(16.5, 3.5), (19.5, 6.5), (7.0, 19.0), (3.0, 20.0), (4.0, 16.0), (16.5, 3.5)]);
        }
        Icon::Refresh => {
            painter.add(Shape::line(arc(&g, 12.0, 12.0, 9.0, 0.0, 312.0), s));
            line(&[(21.0, 3.0), (21.0, 8.0), (16.0, 8.0)]);
            line(&[(18.0, 5.3), (21.0, 8.0)]);
        }
        Icon::Plus => {
            line(&[(12.0, 5.0), (12.0, 19.0)]);
            line(&[(5.0, 12.0), (19.0, 12.0)]);
        }
        Icon::More => {
            dot(5.0, 12.0, 1.8);
            dot(12.0, 12.0, 1.8);
            dot(19.0, 12.0, 1.8);
        }
        Icon::ChevronLeft => {
            line(&[(15.0, 18.0), (9.0, 12.0), (15.0, 6.0)]);
        }
        Icon::ChevronDown => {
            line(&[(6.0, 9.0), (12.0, 15.0), (18.0, 9.0)]);
        }
        Icon::Folder => {
            painter.add(Shape::closed_line(
                g.pts(&[
                    (3.0, 7.0),
                    (4.0, 5.4),
                    (5.0, 5.0),
                    (9.0, 5.0),
                    (11.0, 7.0),
                    (19.0, 7.0),
                    (20.6, 7.6),
                    (21.0, 9.0),
                    (21.0, 17.0),
                    (20.4, 18.4),
                    (19.0, 19.0),
                    (5.0, 19.0),
                    (3.6, 18.4),
                    (3.0, 17.0),
                ]),
                s,
            ));
        }
        Icon::Fullscreen => {
            line(&[(4.0, 9.0), (4.0, 4.0), (9.0, 4.0)]);
            line(&[(20.0, 9.0), (20.0, 4.0), (15.0, 4.0)]);
            line(&[(4.0, 15.0), (4.0, 20.0), (9.0, 20.0)]);
            line(&[(20.0, 15.0), (20.0, 20.0), (15.0, 20.0)]);
        }
        Icon::StopSquare => {
            painter.rect_filled(g.rect(5.0, 5.0, 14.0, 14.0), CornerRadius::same((2.0 * g.k) as u8), color);
        }
        Icon::Circle => {
            painter.circle_stroke(g.p(12.0, 12.0), 7.0 * g.k, s);
        }
        Icon::Square => {
            rrect(6.0, 6.0, 12.0, 12.0, 2.0);
        }
        Icon::Keyboard => {
            rrect(3.0, 6.0, 18.0, 12.0, 2.0);
            dot(7.0, 10.0, 1.1);
            dot(11.0, 10.0, 1.1);
            dot(15.0, 10.0, 1.1);
            line(&[(8.0, 14.0), (16.0, 14.0)]);
        }
        Icon::Check => {
            line(&[(5.0, 12.0), (10.0, 17.0), (20.0, 7.0)]);
        }
        Icon::Hand => {
            // Four fingers and a rounded palm.
            line(&[(6.0, 14.0), (6.0, 8.0)]);
            line(&[(10.0, 11.0), (10.0, 5.0)]);
            line(&[(14.0, 10.0), (14.0, 4.0)]);
            line(&[(18.0, 11.0), (18.0, 7.0)]);
            // Lower half circle from the left finger to the right edge.
            painter.add(Shape::line(arc(&g, 13.0, 14.0, 7.0, 180.0, 0.0).into_iter().rev().collect(), s));
            line(&[(20.0, 14.0), (20.0, 12.0), (18.0, 11.0)]);
        }
        Icon::Download => {
            line(&[(12.0, 4.0), (12.0, 16.0)]);
            line(&[(6.0, 10.0), (12.0, 16.0), (18.0, 10.0)]);
            line(&[(5.0, 20.0), (19.0, 20.0)]);
        }
        Icon::Close => {
            line(&[(6.0, 6.0), (18.0, 18.0)]);
            line(&[(18.0, 6.0), (6.0, 18.0)]);
        }
        Icon::Wifi => {
            painter.add(Shape::line(arc(&g, 12.0, 19.5, 9.9, 225.0, 315.0), s));
            painter.add(Shape::line(arc(&g, 12.0, 19.5, 4.95, 225.0, 315.0), s));
            dot(12.0, 19.5, 1.2);
        }
        Icon::Pause => {
            rrect(6.0, 5.0, 4.0, 14.0, 1.0);
            rrect(14.0, 5.0, 4.0, 14.0, 1.0);
        }
        Icon::Play => {
            painter.add(Shape::closed_line(g.pts(&[(7.0, 4.5), (19.0, 12.0), (7.0, 19.5)]), s));
        }
        Icon::ChevronRight => {
            line(&[(9.0, 18.0), (15.0, 12.0), (9.0, 6.0)]);
        }
        Icon::Expand => {
            line(&[(15.0, 3.0), (21.0, 3.0), (21.0, 9.0)]);
            line(&[(21.0, 3.0), (14.0, 10.0)]);
            line(&[(9.0, 21.0), (3.0, 21.0), (3.0, 15.0)]);
            line(&[(3.0, 21.0), (10.0, 14.0)]);
        }
        Icon::Collapse => {
            line(&[(4.0, 14.0), (10.0, 14.0), (10.0, 20.0)]);
            line(&[(3.0, 21.0), (10.0, 14.0)]);
            line(&[(20.0, 10.0), (14.0, 10.0), (14.0, 4.0)]);
            line(&[(21.0, 3.0), (14.0, 10.0)]);
        }
        Icon::Image => {
            rrect(3.0, 3.0, 18.0, 18.0, 2.0);
            painter.circle_stroke(g.p(9.0, 9.0), 2.0 * g.k, s);
            line(&[(21.0, 15.0), (16.0, 10.0), (5.0, 21.0)]);
        }
        Icon::Film => {
            rrect(3.0, 4.0, 18.0, 16.0, 2.0);
            line(&[(7.0, 4.0), (7.0, 20.0)]);
            line(&[(17.0, 4.0), (17.0, 20.0)]);
            line(&[(3.0, 12.0), (21.0, 12.0)]);
            line(&[(3.0, 8.0), (7.0, 8.0)]);
            line(&[(3.0, 16.0), (7.0, 16.0)]);
            line(&[(17.0, 8.0), (21.0, 8.0)]);
            line(&[(17.0, 16.0), (21.0, 16.0)]);
        }
        Icon::Music => {
            line(&[(9.0, 18.0), (9.0, 5.0), (21.0, 3.0), (21.0, 16.0)]);
            painter.circle_stroke(g.p(6.0, 18.0), 3.0 * g.k, s);
            painter.circle_stroke(g.p(18.0, 16.0), 3.0 * g.k, s);
        }
        Icon::File => {
            painter.add(Shape::closed_line(g.pts(&[(14.0, 2.0), (6.0, 2.0), (4.5, 3.5), (4.5, 20.5), (6.0, 22.0), (18.0, 22.0), (19.5, 20.5), (19.5, 7.5)]), s));
            line(&[(14.0, 2.0), (14.0, 7.5), (19.5, 7.5), (14.0, 2.0)]);
        }
        Icon::Lock => {
            rrect(5.0, 11.0, 14.0, 10.0, 2.0);
            painter.add(Shape::line(arc(&g, 12.0, 7.0, 4.0, 180.0, 360.0), s));
            line(&[(8.0, 7.0), (8.0, 11.0)]);
            line(&[(16.0, 7.0), (16.0, 11.0)]);
        }
    }
}
