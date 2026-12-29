//! The outline icons, on a 20-unit grid with a 1.5-unit stroke.

use super::*;

// ----------------------------------------------------------------- Icons

/// The outline icons, on a 20-unit grid with a 1.5-unit stroke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    /// Home: your computers.
    Home,
    /// Folds the sidebar, and back: a window with its left part ruled off.
    Sidebar,
    /// Screens beside each other: Open All, Side by Side.
    SideBySide,
    Fleet,
    Desktop,
    Laptop,
    Server,
    Phone,
    Tablet,
    Terminal,
    AddScreen,
    Settings,
    Plus,
    Search,
    Check,
    Close,
    More,
    Copy,
    ArrowRight,
    ChevronDown,
    ChevronUp,
    ChevronRight,
    Link,
    Refresh,
    Leave,
    List,
    Update,
    Focus,
    /// Opens in another program: a box with an arrow leaving it.
    External,
    /// Wakes a sleeping computer: the power symbol.
    Power,
    /// A folder in a file list: a tab on its top left.
    Folder,
    /// New Folder: the folder with a plus inside.
    FolderPlus,
    /// A file in a file list: a page with its corner folded.
    File,
    /// Back, in a file list.
    ArrowLeft,
    /// Up to the folder this one is in.
    ArrowUp,
    /// Download: an arrow down onto a line. Update is the arrow into a
    /// tray.
    Download,
    /// Upload: an arrow up from a line.
    Upload,
    /// Show Hidden Files: an eye.
    Eye,
    /// Hide what is shown (a secret's Hide): the eye, struck through.
    EyeOff,
    /// One at a Time: one screen under a row of tabs.
    Tabs,
    /// Full Screen: four corners pointing out.
    FullScreen,
    /// Capture Keys: a keyboard.
    Keyboard,
    /// Game controllers connected here: a controller.
    Controller,
    /// Sound, and sound muted: a speaker, with waves or a cross.
    Sound,
    SoundOff,
    /// A computer's monitors: two screens of different sizes.
    Monitors,
    /// Session statistics: a pulse line.
    Statistics,
    /// The picture turned down, or not kept up with: a dial, its needle
    /// low (brand/README.md, "Picture State").
    Gauge,
    /// Rename: a pencil.
    Pencil,
    /// A recovery code: a key.
    Key,
    /// What an admin device is: a shield.
    Shield,
    /// A key kept behind something: a padlock.
    Lock,
    /// Host Only: an arrow going in and none coming out.
    Inbound,
    /// Fleet changes unlocked: the padlock, its shackle open.
    Unlock,
    /// Keyboard Shortcuts: a question mark in a circle.
    Help,
}

/// The points of a line whose corners turn on `radius`, as every corner
/// of the kit's drawings does; its ends stay where they are.
fn turned(points: &[Pos2], radius: f32, closed: bool) -> Vec<Pos2> {
    const STEPS: usize = 4;
    let n = points.len();
    let mut out = Vec::with_capacity(n * STEPS);
    for (i, &p) in points.iter().enumerate() {
        if !closed && (i == 0 || i == n - 1) {
            out.push(p);
            continue;
        }
        let (from, to) = (points[(i + n - 1) % n] - p, points[(i + 1) % n] - p);
        // Never past the middle of a side, which the next corner shares.
        let reach = radius.min(from.length() / 2.0).min(to.length() / 2.0);
        let (a, b) = (p + from.normalized() * reach, p + to.normalized() * reach);
        for step in 0..=STEPS {
            let t = step as f32 / STEPS as f32;
            let (u, v) = (a + (p - a) * t, p + (b - p) * t);
            out.push(u + (v - u) * t);
        }
    }
    out
}

/// Draws an icon inside `rect` (square) in `color`.
pub fn draw_icon(painter: &egui::Painter, icon: Icon, rect: Rect, color: Color32) {
    let s = rect.width() / 20.0;
    let stroke = Stroke::new(size::ICON_STROKE * s.max(0.8), color);
    let at = |x: f32, y: f32| pos2(rect.left() + x * s, rect.top() + y * s);
    // Its corners as arcs of its own: egui rounds a corner to whole points,
    // which at this size is a circle.
    let rr = |x0: f32, y0: f32, x1: f32, y1: f32, r: f32| {
        const STEPS: usize = 6;
        let mut pts = Vec::with_capacity((STEPS + 1) * 4);
        for (cx, cy, from) in [
            (x1 - r, y0 + r, -90.0f32),
            (x1 - r, y1 - r, 0.0),
            (x0 + r, y1 - r, 90.0),
            (x0 + r, y0 + r, 180.0),
        ] {
            for i in 0..=STEPS {
                let a = (from + 90.0 * i as f32 / STEPS as f32).to_radians();
                pts.push(at(cx + r * a.cos(), cy + r * a.sin()));
            }
        }
        painter.add(Shape::closed_line(pts, stroke));
    };
    let line = |pts: &[(f32, f32)]| {
        let pts: Vec<Pos2> = pts.iter().map(|(x, y)| at(*x, *y)).collect();
        // Round ends, once the line is thick enough to show them.
        if stroke.width >= 2.0 {
            for end in [pts[0], pts[pts.len() - 1]] {
                painter.circle_filled(end, stroke.width / 2.0, color);
            }
        }
        painter.add(Shape::line(turned(&pts, 0.6 * s, false), stroke));
    };
    let closed = |pts: &[(f32, f32)]| {
        let pts: Vec<Pos2> = pts.iter().map(|(x, y)| at(*x, *y)).collect();
        painter.add(Shape::closed_line(turned(&pts, 1.5 * s, true), stroke));
    };
    let dot = |x: f32, y: f32, r: f32| painter.circle_filled(at(x, y), r * s, color);
    let arc = |cx: f32, cy: f32, r: f32, from: f32, to: f32| {
        let n = 16;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let a = (from + (to - from) * i as f32 / n as f32).to_radians();
                at(cx + r * a.cos(), cy + r * a.sin())
            })
            .collect();
        painter.add(Shape::line(pts, stroke));
    };
    match icon {
        Icon::Home => {
            // One outline: the door is a gap in it.
            closed(&[
                (3.5, 9.0),
                (10.0, 3.4),
                (16.5, 9.0),
                (16.5, 17.0),
                (12.0, 17.0),
                (12.0, 12.5),
                (8.0, 12.5),
                (8.0, 17.0),
                (3.5, 17.0),
            ]);
        }
        Icon::Sidebar => {
            rr(2.5, 3.5, 17.5, 16.5, 2.5);
            line(&[(8.0, 3.5), (8.0, 16.5)]);
        }
        Icon::SideBySide => {
            rr(2.5, 4.0, 9.5, 16.0, 1.8);
            rr(11.0, 4.0, 17.5, 16.0, 1.8);
        }
        Icon::Fleet => {
            for (x, y) in [(3.0, 3.0), (11.0, 3.0), (3.0, 11.0), (11.0, 11.0)] {
                rr(x, y, x + 6.0, y + 6.0, 1.8);
            }
        }
        // The screen shape on its foot.
        Icon::Desktop => {
            rr(2.5, 3.5, 17.5, 14.0, 2.5);
            line(&[(7.0, 17.0), (13.0, 17.0)]);
        }
        Icon::Laptop => {
            rr(4.0, 4.5, 16.0, 12.5, 2.0);
            line(&[(2.0, 15.5), (18.0, 15.5)]);
        }
        Icon::Server => {
            rr(3.0, 3.0, 17.0, 9.0, 2.0);
            rr(3.0, 11.0, 17.0, 17.0, 2.0);
            dot(6.0, 6.0, 0.9);
            dot(6.0, 14.0, 0.9);
        }
        Icon::Phone => {
            rr(6.0, 2.5, 14.0, 17.5, 2.5);
            line(&[(9.0, 15.0), (11.0, 15.0)]);
        }
        Icon::Tablet => {
            rr(3.5, 2.5, 16.5, 17.5, 2.5);
            line(&[(9.0, 15.0), (11.0, 15.0)]);
        }
        Icon::Terminal => {
            rr(2.5, 3.5, 17.5, 16.5, 2.5);
            line(&[(6.0, 8.0), (8.5, 10.0), (6.0, 12.0)]);
            line(&[(10.0, 12.5), (14.0, 12.5)]);
        }
        Icon::Settings => {
            line(&[(3.0, 6.5), (9.0, 6.5)]);
            line(&[(13.0, 6.5), (17.0, 6.5)]);
            line(&[(3.0, 13.5), (6.0, 13.5)]);
            line(&[(10.0, 13.5), (17.0, 13.5)]);
            painter.circle_stroke(at(11.0, 6.5), 2.0 * s, stroke);
            painter.circle_stroke(at(8.0, 13.5), 2.0 * s, stroke);
        }
        Icon::Plus => {
            line(&[(10.0, 4.0), (10.0, 16.0)]);
            line(&[(4.0, 10.0), (16.0, 10.0)]);
        }
        Icon::Search => {
            painter.circle_stroke(at(9.0, 9.0), 5.0 * s, stroke);
            line(&[(12.8, 12.8), (16.5, 16.5)]);
        }
        Icon::Check => line(&[(4.5, 10.5), (8.0, 14.0), (15.5, 6.0)]),
        Icon::Close => {
            line(&[(5.0, 5.0), (15.0, 15.0)]);
            line(&[(15.0, 5.0), (5.0, 15.0)]);
        }
        Icon::More => {
            for x in [5.0, 10.0, 15.0] {
                dot(x, 10.0, 1.3);
            }
        }
        Icon::Copy => {
            rr(7.0, 7.0, 16.5, 16.5, 2.0);
            line(&[
                (4.0, 12.5),
                (3.5, 12.5),
                (3.5, 3.5),
                (12.5, 3.5),
                (12.5, 4.0),
            ]);
        }
        Icon::ArrowRight => {
            line(&[(4.0, 10.0), (16.0, 10.0)]);
            line(&[(11.5, 5.5), (16.0, 10.0), (11.5, 14.5)]);
        }
        Icon::ChevronDown => line(&[(6.0, 8.0), (10.0, 12.0), (14.0, 8.0)]),
        Icon::ChevronUp => line(&[(6.0, 12.0), (10.0, 8.0), (14.0, 12.0)]),
        Icon::ChevronRight => line(&[(8.0, 6.0), (12.0, 10.0), (8.0, 14.0)]),
        Icon::Link => {
            rr(2.5, 7.0, 11.0, 13.0, 3.0);
            rr(9.0, 7.0, 17.5, 13.0, 3.0);
        }
        Icon::Power => {
            arc(10.0, 11.0, 6.5, -50.0, 230.0);
            line(&[(10.0, 2.5), (10.0, 10.0)]);
        }
        Icon::Refresh => {
            arc(10.0, 10.0, 6.0, -60.0, 240.0);
            line(&[(13.0, 2.8), (13.0, 4.8), (11.0, 4.8)]);
        }
        Icon::Leave => {
            line(&[(8.0, 3.5), (3.5, 3.5), (3.5, 16.5), (8.0, 16.5)]);
            line(&[(8.0, 10.0), (17.0, 10.0)]);
            line(&[(13.5, 6.5), (17.0, 10.0), (13.5, 13.5)]);
        }
        Icon::List => {
            for y in [5.0, 10.0, 15.0] {
                dot(3.5, y, 1.0);
                line(&[(7.0, y), (17.0, y)]);
            }
        }
        Icon::Pencil => {
            closed(&[
                (3.5, 16.5),
                (4.2, 12.8),
                (13.2, 3.8),
                (16.2, 6.8),
                (7.2, 15.8),
            ]);
            line(&[(11.2, 5.8), (14.2, 8.8)]);
        }
        Icon::Key => {
            painter.circle_stroke(at(6.5, 13.5), 3.5 * s, stroke);
            line(&[(9.0, 11.0), (16.5, 3.5)]);
            line(&[(13.5, 6.5), (16.0, 9.0)]);
        }
        Icon::Shield => {
            closed(&[
                (10.0, 2.5),
                (16.0, 4.8),
                (16.0, 9.5),
                (14.8, 13.2),
                (10.0, 17.5),
                (5.2, 13.2),
                (4.0, 9.5),
                (4.0, 4.8),
            ]);
        }
        Icon::Lock => {
            rr(4.0, 9.0, 16.0, 17.0, 2.0);
            line(&[(6.5, 9.0), (6.5, 6.5)]);
            line(&[(13.5, 9.0), (13.5, 6.5)]);
            arc(10.0, 6.5, 3.5, 180.0, 360.0);
        }
        Icon::Inbound => {
            line(&[(2.5, 10.0), (12.0, 10.0)]);
            line(&[(8.5, 6.5), (12.0, 10.0), (8.5, 13.5)]);
            line(&[(11.5, 3.5), (16.5, 3.5), (16.5, 16.5), (11.5, 16.5)]);
        }
        Icon::Unlock => {
            rr(4.0, 9.0, 16.0, 17.0, 2.0);
            line(&[(6.5, 9.0), (6.5, 4.5)]);
            arc(10.0, 4.5, 3.5, 180.0, 360.0);
            line(&[(13.5, 4.5), (13.5, 5.5)]);
        }
        Icon::Help => {
            painter.circle_stroke(at(10.0, 10.0), 7.5 * s, stroke);
            arc(10.0, 7.8, 2.4, 180.0, 410.0);
            line(&[(11.6, 9.6), (10.0, 10.8), (10.0, 11.8)]);
            dot(10.0, 14.3, 0.9);
        }
        Icon::Update => {
            line(&[(10.0, 3.0), (10.0, 12.5)]);
            line(&[(6.0, 8.5), (10.0, 12.5), (14.0, 8.5)]);
            line(&[(3.5, 13.0), (3.5, 16.5), (16.5, 16.5), (16.5, 13.0)]);
        }
        Icon::Focus => {
            rr(2.5, 5.5, 14.5, 17.5, 2.0);
            line(&[(9.5, 10.5), (17.0, 3.0)]);
            line(&[(12.0, 3.0), (17.0, 3.0), (17.0, 8.0)]);
        }
        Icon::Folder | Icon::FolderPlus => {
            closed(&[
                (2.5, 4.5),
                (7.5, 4.5),
                (9.5, 6.5),
                (17.5, 6.5),
                (17.5, 16.0),
                (2.5, 16.0),
            ]);
            if icon == Icon::FolderPlus {
                line(&[(10.0, 8.5), (10.0, 13.5)]);
                line(&[(7.5, 11.0), (12.5, 11.0)]);
            }
        }
        Icon::File => {
            closed(&[
                (4.5, 3.5),
                (4.5, 16.5),
                (15.5, 16.5),
                (15.5, 7.5),
                (11.5, 3.5),
            ]);
            line(&[(11.5, 3.5), (11.5, 7.5), (15.5, 7.5)]);
        }
        Icon::ArrowLeft => {
            line(&[(16.0, 10.0), (4.0, 10.0)]);
            line(&[(9.0, 5.0), (4.0, 10.0), (9.0, 15.0)]);
        }
        Icon::ArrowUp => {
            line(&[(10.0, 16.0), (10.0, 4.0)]);
            line(&[(5.0, 9.0), (10.0, 4.0), (15.0, 9.0)]);
        }
        Icon::Download => {
            line(&[(10.0, 3.0), (10.0, 13.0)]);
            line(&[(5.5, 8.5), (10.0, 13.0), (14.5, 8.5)]);
            line(&[(4.0, 16.5), (16.0, 16.5)]);
        }
        Icon::Upload => {
            line(&[(10.0, 16.0), (10.0, 6.0)]);
            line(&[(5.5, 10.5), (10.0, 6.0), (14.5, 10.5)]);
            line(&[(4.0, 3.0), (16.0, 3.0)]);
        }
        Icon::Eye => {
            let top: Vec<(f32, f32)> = (0..=12)
                .map(|i| {
                    let t = i as f32 / 12.0;
                    (
                        2.5 + 15.0 * t,
                        10.0 - 5.5 * (t * std::f32::consts::PI).sin(),
                    )
                })
                .collect();
            let bottom: Vec<(f32, f32)> = top.iter().rev().map(|(x, y)| (*x, 20.0 - y)).collect();
            closed(&[top, bottom[1..bottom.len() - 1].to_vec()].concat());
            painter.circle_stroke(at(10.0, 10.0), 2.5 * s, stroke);
        }
        Icon::EyeOff => {
            let top: Vec<(f32, f32)> = (0..=12)
                .map(|i| {
                    let t = i as f32 / 12.0;
                    (
                        2.5 + 15.0 * t,
                        10.0 - 5.5 * (t * std::f32::consts::PI).sin(),
                    )
                })
                .collect();
            let bottom: Vec<(f32, f32)> = top.iter().rev().map(|(x, y)| (*x, 20.0 - y)).collect();
            closed(&[top, bottom[1..bottom.len() - 1].to_vec()].concat());
            painter.circle_stroke(at(10.0, 10.0), 2.5 * s, stroke);
            line(&[(3.5, 16.5), (16.5, 3.5)]);
        }
        Icon::Tabs => {
            rr(2.5, 6.5, 17.5, 16.5, 2.0);
            line(&[(4.0, 3.5), (9.0, 3.5)]);
            line(&[(11.0, 3.5), (16.0, 3.5)]);
        }
        Icon::FullScreen => {
            line(&[(3.5, 7.5), (3.5, 3.5), (7.5, 3.5)]);
            line(&[(12.5, 3.5), (16.5, 3.5), (16.5, 7.5)]);
            line(&[(16.5, 12.5), (16.5, 16.5), (12.5, 16.5)]);
            line(&[(7.5, 16.5), (3.5, 16.5), (3.5, 12.5)]);
        }
        Icon::Controller => {
            rr(2.0, 6.0, 18.0, 15.0, 4.5);
            line(&[(6.5, 8.75), (6.5, 12.25)]);
            line(&[(4.75, 10.5), (8.25, 10.5)]);
            dot(13.0, 9.5, 0.9);
            dot(15.0, 11.5, 0.9);
        }
        Icon::Keyboard => {
            rr(2.0, 5.0, 18.0, 15.0, 2.0);
            for x in [5.5, 8.5, 11.5, 14.5] {
                dot(x, 8.5, 0.8);
            }
            line(&[(6.5, 12.0), (13.5, 12.0)]);
        }
        Icon::Sound | Icon::SoundOff => {
            closed(&[
                (3.0, 8.0),
                (6.0, 8.0),
                (10.0, 4.5),
                (10.0, 15.5),
                (6.0, 12.0),
                (3.0, 12.0),
            ]);
            if icon == Icon::Sound {
                arc(10.0, 10.0, 3.5, -45.0, 45.0);
                arc(10.0, 10.0, 6.5, -45.0, 45.0);
            } else {
                line(&[(13.0, 7.5), (17.5, 12.5)]);
                line(&[(17.5, 7.5), (13.0, 12.5)]);
            }
        }
        // Two screens of different sizes on one desk line, as the viewer
        // draws it.
        Icon::Monitors => {
            rr(1.5, 3.5, 11.5, 11.0, 1.5);
            rr(13.0, 6.5, 18.5, 11.0, 1.25);
            line(&[(6.5, 11.0), (6.5, 15.5)]);
            line(&[(15.75, 11.0), (15.75, 15.5)]);
            line(&[(2.5, 15.5), (17.5, 15.5)]);
        }
        // A dial's upper half on its base line, the needle low, toward
        // the left.
        Icon::Gauge => {
            arc(10.0, 14.0, 7.5, 180.0, 360.0);
            line(&[(2.5, 14.0), (17.5, 14.0)]);
            line(&[(10.0, 14.0), (6.0, 10.5)]);
        }
        Icon::Statistics => {
            line(&[
                (2.0, 10.5),
                (6.0, 10.5),
                (8.0, 5.0),
                (11.5, 15.5),
                (13.5, 10.5),
                (18.0, 10.5),
            ]);
        }
        // One screen on its stand with a plus in it: a screen to add.
        Icon::AddScreen => {
            rr(2.0, 3.5, 18.0, 13.5, 1.5);
            line(&[(10.0, 13.5), (10.0, 16.5)]);
            line(&[(6.5, 16.5), (13.5, 16.5)]);
            line(&[(10.0, 6.0), (10.0, 11.0)]);
            line(&[(7.5, 8.5), (12.5, 8.5)]);
        }
        Icon::External => {
            line(&[
                (9.0, 4.5),
                (4.5, 4.5),
                (4.5, 15.5),
                (15.5, 15.5),
                (15.5, 11.0),
            ]);
            line(&[(9.5, 10.5), (16.0, 4.0)]);
            line(&[(11.5, 4.0), (16.0, 4.0), (16.0, 8.5)]);
        }
    }
}
