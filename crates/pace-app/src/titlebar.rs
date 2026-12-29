//! The window's own title bar: one row at the top that is the open strip
//! too, so there is no system frame above it.
//!
//! On Windows and Linux the app draws Minimize, Maximize or Restore and
//! Close at the row's right, moves the window from the row's empty parts
//! and resizes it from its edges. On a Mac the system's traffic lights
//! stay, inset at the row's left over a full-size content view.
//!
//! A desktop that insists on its own frame (a Wayland compositor that
//! answers with server-side decorations, an X11 window manager that
//! ignores the request) keeps it: the row then draws no buttons and no
//! edges of its own, so a window never has two sets ([`Frame::System`]).
//!
//! Windows 11 opens its snap layouts from the Maximize button only when
//! the system believes the pointer is on a real one, so that one button
//! answers the system's hit test (`snap`).

use crate::{
    input::Taps,
    theme::{self, Type, radius, size, space},
    widgets,
};
use eframe::egui::{
    self, Color32, CornerRadius, CursorIcon, Id, LayerId, Order, PointerButton, Rect,
    ResizeDirection, Sense, Stroke, StrokeKind, Ui, ViewportBuilder, ViewportCommand, pos2, vec2,
};
use winit::window::Window;

/// Who draws the window's frame.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Frame {
    /// The app: its buttons, its edges (Windows, Linux).
    Own,
    /// The system's traffic lights, over the app's row (a Mac).
    Lights,
    /// The desktop insisted on its own frame.
    System,
}

/// How far a window manager's frame must rise above the content to count
/// as a title bar, not a thin border.
#[cfg(target_os = "linux")]
const FRAME_TOP: f32 = space::S2;

/// How wide the edges that resize the window are, and how far along an
/// edge a corner reaches.
const GRIP: f32 = space::S1;
const GRIP_CORNER: f32 = space::S3;

/// A window button's width; it is the row's height tall. The last one
/// reaches the window's edge, so a pointer thrown into the corner is on it.
const BUTTON: f32 = 42.0;
/// From the last button's middle to the window's edge, past half its
/// width.
const BUTTONS_END: f32 = space::S1 + space::S0_5;

/// Where the row's own content starts on a Mac: past the traffic lights.
pub const LIGHTS_END: f32 = 76.0;

/// The corner where the page meets the sidebar and the row.
pub const BODY_CORNER: CornerRadius = CornerRadius {
    nw: radius::PAGE as u8,
    ne: 0,
    sw: 0,
    se: 0,
};

/// The window as the app asks for it.
pub fn builder(viewport: ViewportBuilder) -> ViewportBuilder {
    if cfg!(target_os = "macos") {
        viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
    } else {
        viewport.with_decorations(false)
    }
}

/// The corner of the window itself, for what runs along its edge: a Mac's,
/// by its system's version, and none in full screen or on Linux and
/// Windows, whose window the app draws square.
pub fn window_corner(ctx: &egui::Context) -> f32 {
    if ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
        return 0.0;
    }
    #[cfg(target_os = "macos")]
    {
        mac::window_corner()
    }
    #[cfg(not(target_os = "macos"))]
    {
        0.0
    }
}

/// The corner of something `inset` from the window's edge: concentric with
/// the window's where it has one, else the shape's `own`.
pub fn along_edge(ctx: &egui::Context, inset: f32, own: f32) -> f32 {
    match window_corner(ctx) {
        corner if corner > 0.0 => radius::concentric(corner, inset),
        _ => own,
    }
}

/// A tab's height, never shorter than its label's line and 4 above and
/// below.
pub fn tab_height(ctx: &egui::Context) -> f32 {
    pace_brand::strip::TAB.max(theme::line(ctx, Type::Label) + space::S2)
}

/// A sheet's content, scrolling as one with the room above and below it.
pub fn on_sheet(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    use pace_brand::tokens::layout::setup_desktop as L;
    // Its scrollbar keeps out of the sheet's round corner.
    let mut lane = ui.available_rect_before_wrap();
    lane.min.y += radius::PAGE;
    widgets::scroll(id).scroll_bar_rect(lane).show(ui, |ui| {
        ui.add_space(L::TOP);
        add(ui);
        ui.add_space(L::BOTTOM);
    });
}

/// The row's height.
pub fn height(ctx: &egui::Context) -> f32 {
    size::TITLE_ROW.max(tab_height(ctx) + space::S4)
}

/// A page where there is no sidebar (first run, a device removed from its
/// fleet): one sheet on the window's ground, under the title row. What
/// scrolls on it runs to its edges ([`on_sheet`]).
pub fn sheet(ctx: &egui::Context) -> egui::CentralPanel {
    let p = theme::palette(ctx);
    egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(p.background).corner_radius(
        CornerRadius {
            nw: radius::PAGE as u8,
            ne: radius::PAGE as u8,
            sw: 0,
            se: 0,
        },
    ))
}

fn frame_id() -> Id {
    Id::unique("window-frame")
}

/// Who draws the frame, as last seen.
pub fn frame(ctx: &egui::Context) -> Frame {
    ctx.data(|d| d.get_temp(frame_id()))
        .unwrap_or(if cfg!(target_os = "macos") {
            Frame::Lights
        } else {
            Frame::Own
        })
}

/// Once a frame, before anything is drawn: sees who has the frame, and
/// keeps the system's parts of it in place.
pub fn update(ctx: &egui::Context, window: Option<&Window>) {
    let now = decide(ctx, window);
    ctx.data_mut(|d| d.insert_temp(frame_id(), now));
    #[cfg(target_os = "macos")]
    if let Some(window) = window
        && !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
    {
        mac::seat_lights(window, f64::from(height(ctx)));
    }
    #[cfg(windows)]
    if let Some(window) = window {
        snap::install(window, ctx);
    }
}

fn decide(ctx: &egui::Context, window: Option<&Window>) -> Frame {
    if cfg!(target_os = "macos") {
        return Frame::Lights;
    }
    let _ = (ctx, window);
    #[cfg(target_os = "linux")]
    if let Some(window) = window {
        // Wayland: what the compositor answered. X11: what the window
        // manager did, which is a frame above the content or none.
        let framed = ctx.input(|i| {
            let v = i.viewport();
            match (v.outer_rect, v.inner_rect) {
                (Some(outer), Some(inner)) => inner.top() - outer.top() >= FRAME_TOP,
                _ => false,
            }
        });
        if window.is_decorated() || framed {
            return Frame::System;
        }
    }
    Frame::Own
}

fn maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// Where a row with no sidebar beside it starts: past a Mac's traffic
/// lights, which full screen takes away.
pub fn row_start(ctx: &egui::Context) -> f32 {
    if frame(ctx) == Frame::Lights && !fullscreen(ctx) {
        LIGHTS_END
    } else {
        space::S2
    }
}

fn fullscreen(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

fn toggle_maximized(ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized(ctx)));
}

/// Makes `rect` a part of the title bar: dragging moves the window, a
/// double click maximizes it, a secondary click opens the system's window
/// menu where it has one. Called before what sits on the row, which then
/// takes its own presses. Returns whether it was pressed: moving the
/// window should leave the keyboard where it was, so the caller gives it
/// back.
pub fn drag_zone(ui: &Ui, rect: Rect, salt: &str, taps: &Taps) -> bool {
    let ctx = ui.ctx();
    if frame(ctx) == Frame::System {
        return false;
    }
    // Pressed and dragged, never focused: Tab passes over the row's
    // empty part to the controls on it.
    let r = ui.interact(
        rect,
        Id::unique(("title-drag", salt)),
        Sense::CLICK | Sense::DRAG,
    );
    if r.double_clicked() {
        toggle_maximized(ctx);
    } else if r.drag_started_by(PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if r.secondary_clicked()
        && let (Some(at), Some(window)) = (r.interact_pointer_pos(), taps.window())
    {
        let ppp = f64::from(ctx.pixels_per_point());
        window.show_window_menu(winit::dpi::PhysicalPosition::new(
            f64::from(at.x) * ppp,
            f64::from(at.y) * ppp,
        ));
    }
    r.clicked() || r.drag_started()
}

/// The row alone, for the screens that have no sidebar (first run,
/// joining, a device removed from its fleet).
pub fn bare_row(ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let row = egui::Panel::top("title-row")
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::new().fill(p.ground))
        .show(ui, |ui| {
            let (row, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), height(&ctx)), Sense::hover());
            row
        })
        .inner;
    ctx.data_mut(|d| d.insert_temp(Id::unique("bare-row-controls"), row));
}

/// The bare row's window controls, drawn after the page so Tab reaches
/// them last, as they read: the page first.
pub fn bare_row_controls(ctx: &egui::Context, taps: &Taps) {
    let Some(row) = ctx.data_mut(|d| {
        let row = d.get_temp::<Rect>(Id::unique("bare-row-controls"));
        d.remove::<Rect>(Id::unique("bare-row-controls"));
        row
    }) else {
        return;
    };
    // The drag zone is in this layer, which covers the row, before the
    // buttons (as on the open strip, `App::strip_controls`).
    egui::Area::new(Id::unique("bare-row-controls-area"))
        .fixed_pos(row.min)
        .order(egui::Order::Middle)
        .sense(Sense::hover())
        .show(ctx, |ui| {
            ui.set_min_size(row.size());
            let _ = drag_zone(ui, row, "bare", taps);
            controls(ui, row);
        });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Button {
    Minimize,
    Maximize,
    Restore,
    Close,
}

/// Where [`controls`] will start in `row`, without drawing them: what is
/// left of the row ends there.
pub fn controls_left(ctx: &egui::Context, row: Rect) -> f32 {
    if frame(ctx) != Frame::Own || fullscreen(ctx) {
        row.right()
    } else {
        row.right() - BUTTONS_END - BUTTON * 3.0
    }
}

/// Minimize, Maximize or Restore, and Close, at the right of `row`, where
/// the app draws the frame. Returns where what is left of the row ends.
pub fn controls(ui: &mut Ui, row: Rect) -> f32 {
    let ctx = ui.ctx().clone();
    if frame(&ctx) != Frame::Own || fullscreen(&ctx) {
        #[cfg(windows)]
        snap::set_button(None);
        return row.right();
    }
    let right = row.right() - BUTTONS_END;
    let at = |n: f32| {
        Rect::from_min_max(
            pos2(right - BUTTON * (n + 1.0), row.top()),
            pos2(right - BUTTON * n, row.bottom()),
        )
    };
    let big = if maximized(&ctx) {
        Button::Restore
    } else {
        Button::Maximize
    };
    #[cfg(windows)]
    {
        let ppp = ctx.pixels_per_point();
        let r = at(1.0);
        snap::set_button(Some([
            (r.left() * ppp) as i32,
            (r.top() * ppp) as i32,
            (r.right() * ppp) as i32,
            (r.bottom() * ppp) as i32,
        ]));
    }
    if button(ui, at(2.0), Button::Minimize) {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
    }
    if button(ui, at(1.0), big) {
        toggle_maximized(&ctx);
    }
    // As the system's own close: the app decides there whether that means
    // the tray.
    if button(ui, at(0.0), Button::Close) {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
    right - BUTTON * 3.0
}

fn button(ui: &mut Ui, rect: Rect, which: Button) -> bool {
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let name = match which {
        Button::Minimize => "Minimize",
        Button::Maximize => "Maximize",
        Button::Restore => "Restore",
        Button::Close => "Close",
    };
    let id = Id::unique(("window-button", name));
    let whole = if which == Button::Close {
        Rect::from_min_max(rect.min, rect.max + vec2(BUTTONS_END, 0.0))
    } else {
        rect
    };
    let r = ui.interact(whole, id, Sense::click());
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    // Windows hands the pointer on Maximize to the system (`snap`).
    let hot = r.hovered()
        || (cfg!(windows) && matches!(which, Button::Maximize | Button::Restore) && snap_hovered());
    let hover = theme::animate(&ctx, id.with("hover"), hot, theme::Motion::State);
    let (fill, ink) = if which == Button::Close {
        (
            widgets::lerp_color(Color32::TRANSPARENT, p.danger, hover),
            widgets::lerp_color(p.muted, p.on_danger, hover),
        )
    } else {
        (
            widgets::lerp_color(Color32::TRANSPARENT, p.ground_quiet, hover),
            widgets::lerp_color(p.muted, p.text, hover),
        )
    };
    // A block of the kit's shape in the taller target.
    let block = Rect::from_center_size(rect.center(), vec2(BUTTON - space::S1, size::ICON_BUTTON));
    ui.painter()
        .rect_filled(block, CornerRadius::same(radius::CONTROL as u8), fill);
    paint_glyph(ui, rect, which, ink);
    // The keyboard's place is seen here as on every control.
    widgets::focus_ring(ui, &r, block, radius::CONTROL);
    widgets::tooltip(ui, &r, name, &[]);
    r.clicked()
}

#[cfg(windows)]
fn snap_hovered() -> bool {
    snap::hovered()
}

#[cfg(not(windows))]
fn snap_hovered() -> bool {
    false
}

/// The thin line icons: ten points across, each line one screen pixel on
/// whole pixels, so they stay crisp at any display scale.
fn paint_glyph(ui: &Ui, rect: Rect, which: Button, color: Color32) {
    let ppp = ui.ctx().pixels_per_point();
    let px = ppp.round().max(1.0) / ppp;
    let stroke = Stroke::new(px, color);
    let snap = |v: f32| ((v * ppp).floor() + 0.5) / ppp;
    let c = rect.center();
    let (l, t) = (snap(c.x - 5.0), snap(c.y - 5.0));
    let side = (10.0 * ppp).round() / ppp;
    let (r, b) = (l + side, t + side);
    let painter = ui.painter();
    match which {
        Button::Minimize => {
            let y = snap(c.y);
            painter.line_segment([pos2(l, y), pos2(r, y)], stroke);
        }
        Button::Maximize => {
            painter.rect_stroke(
                Rect::from_min_max(pos2(l, t), pos2(r, b)),
                CornerRadius::same(1),
                stroke,
                StrokeKind::Middle,
            );
        }
        Button::Restore => {
            let step = (2.0 * ppp).round() / ppp;
            painter.rect_stroke(
                Rect::from_min_max(pos2(l, t + step), pos2(r - step, b)),
                CornerRadius::same(1),
                stroke,
                StrokeKind::Middle,
            );
            // The window behind it: only the part that shows.
            painter.line_segment([pos2(l + step, t), pos2(r, t)], stroke);
            painter.line_segment([pos2(r, t), pos2(r, b - step)], stroke);
        }
        Button::Close => {
            let stroke = Stroke::new(px.max(1.0), color);
            painter.line_segment([pos2(l, t), pos2(r, b)], stroke);
            painter.line_segment([pos2(r, t), pos2(l, b)], stroke);
        }
    }
}

/// The window's edges, over everything, while the app draws the frame:
/// they resize it. On Linux a hairline shows where the window ends, since
/// nothing else draws one there.
pub fn edges(ctx: &egui::Context) {
    if frame(ctx) != Frame::Own || fullscreen(ctx) || maximized(ctx) {
        return;
    }
    let whole = ctx.content_rect();
    if cfg!(target_os = "linux") {
        let p = theme::palette(ctx);
        ctx.layer_painter(LayerId::new(Order::Debug, Id::unique("window-edge")))
            .rect_stroke(
                whole,
                CornerRadius::ZERO,
                Stroke::new(size::BORDER, p.border_strong),
                StrokeKind::Inside,
            );
    }
    let (l, r, t, b) = (whole.left(), whole.right(), whole.top(), whole.bottom());
    let c = GRIP_CORNER;
    let g = GRIP;
    use ResizeDirection as D;
    let grips = [
        (D::North, [l + c, t, r - c, t + g], CursorIcon::ResizeNorth),
        (D::South, [l + c, b - g, r - c, b], CursorIcon::ResizeSouth),
        (D::West, [l, t + c, l + g, b - c], CursorIcon::ResizeWest),
        (D::East, [r - g, t + c, r, b - c], CursorIcon::ResizeEast),
        (D::NorthWest, [l, t, l + c, t + g], CursorIcon::ResizeNwSe),
        (D::NorthWest, [l, t, l + g, t + c], CursorIcon::ResizeNwSe),
        (D::NorthEast, [r - c, t, r, t + g], CursorIcon::ResizeNeSw),
        (D::NorthEast, [r - g, t, r, t + c], CursorIcon::ResizeNeSw),
        (D::SouthWest, [l, b - g, l + c, b], CursorIcon::ResizeNeSw),
        (D::SouthWest, [l, b - c, l + g, b], CursorIcon::ResizeNeSw),
        (D::SouthEast, [r - c, b - g, r, b], CursorIcon::ResizeNwSe),
        (D::SouthEast, [r - g, b - c, r, b], CursorIcon::ResizeNwSe),
    ];
    for (n, (direction, [x0, y0, x1, y1], cursor)) in grips.into_iter().enumerate() {
        let rect = Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
        egui::Area::new(Id::unique(("window-grip", n)))
            .order(Order::Debug)
            .fixed_pos(rect.min)
            .constrain(false)
            .show(ctx, |ui| {
                // Dragged, never focused: Tab never stops on the edge.
                let (_, grip) = ui.allocate_exact_size(rect.size(), Sense::CLICK | Sense::DRAG);
                if grip.hovered() || grip.dragged() {
                    ctx.set_cursor_icon(cursor);
                }
                if grip.is_pointer_button_down_on() && ctx.input(|i| i.pointer.primary_pressed()) {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
                }
            });
    }
}

/// The traffic lights, centered on the row. AppKit puts them back when it
/// lays the title bar out again, so this looks once a frame and moves them
/// only when they are not there.
#[cfg(target_os = "macos")]
mod mac {
    use objc2::{msg_send, runtime::AnyObject};
    use objc2_foundation::{NSPoint, NSRect};
    use winit::{
        raw_window_handle::{HasWindowHandle, RawWindowHandle},
        window::Window,
    };

    /// A window's corner, which the system sets and does not publish: 16
    /// from macOS 26 (read off a window's alpha on macOS 27), 10 before.
    pub fn window_corner() -> f32 {
        static MAJOR: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
        let major = *MAJOR.get_or_init(|| {
            objc2_foundation::NSProcessInfo::processInfo()
                .operatingSystemVersion()
                .majorVersion
        });
        if major >= 26 { 16.0 } else { 10.0 }
    }

    /// The first light's left edge, and from one light to the next.
    const LIGHTS_X: f64 = 12.0;
    const LIGHTS_STEP: f64 = 20.0;

    pub fn seat_lights(window: &Window, row: f64) {
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return;
        };
        let view = handle.ns_view.as_ptr().cast::<AnyObject>();
        // SAFETY: called on the main thread, in the app's frame; `view` is
        // the live content view winit gave us, and every object below is
        // checked for null before a message is sent to it. The selectors
        // are AppKit's, with the argument and return types it declares.
        unsafe {
            let ns_window: *mut AnyObject = msg_send![view, window];
            if ns_window.is_null() {
                return;
            }
            let mut buttons = [std::ptr::null_mut::<AnyObject>(); 3];
            for (kind, button) in buttons.iter_mut().enumerate() {
                *button = msg_send![ns_window, standardWindowButton: kind];
                if button.is_null() {
                    return;
                }
            }
            let bar: *mut AnyObject = msg_send![buttons[0], superview];
            if bar.is_null() {
                return;
            }
            let container: *mut AnyObject = msg_send![bar, superview];
            if container.is_null() {
                return;
            }
            let whole: NSRect = msg_send![ns_window, frame];
            let mut held: NSRect = msg_send![container, frame];
            if (held.size.height - row).abs() > 0.5
                || (held.origin.y + held.size.height - whole.size.height).abs() > 0.5
            {
                held.size.height = row;
                held.origin.y = whole.size.height - row;
                let () = msg_send![container, setFrame: held];
            }
            for (n, button) in buttons.into_iter().enumerate() {
                let frame: NSRect = msg_send![button, frame];
                let to = NSPoint::new(
                    LIGHTS_X + n as f64 * LIGHTS_STEP,
                    ((row - frame.size.height) / 2.0).round(),
                );
                if (frame.origin.x - to.x).abs() > 0.5 || (frame.origin.y - to.y).abs() > 0.5 {
                    let () = msg_send![button, setFrameOrigin: to];
                }
            }
        }
    }
}

/// Windows 11's snap layouts open from a Maximize button the system can
/// see: the window's procedure says the pointer is on one there, and the
/// press and release on it are handled here, since they then arrive as
/// the frame's and not the app's.
#[cfg(windows)]
mod snap {
    use eframe::egui;
    use std::sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering::Relaxed},
    };
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::DwmExtendFrameIntoClientArea,
            Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
                ScreenToClient,
            },
        },
        UI::{
            Controls::MARGINS,
            Input::KeyboardAndMouse::{TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent},
            WindowsAndMessaging::{
                CallWindowProcW, GWLP_WNDPROC, GetWindowRect, HTMAXBUTTON, IsZoomed, PostMessageW,
                SC_MAXIMIZE, SC_RESTORE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
                SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos, WM_NCCALCSIZE, WM_NCHITTEST,
                WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE,
                WM_NCMOUSEMOVE, WM_SYSCOMMAND, WNDPROC,
            },
        },
    };
    use winit::{
        raw_window_handle::{HasWindowHandle, RawWindowHandle},
        window::Window,
    };

    /// The button in the window's client pixels; left > right when there
    /// is none.
    static LEFT: AtomicI32 = AtomicI32::new(1);
    static TOP: AtomicI32 = AtomicI32::new(0);
    static RIGHT: AtomicI32 = AtomicI32::new(0);
    static BOTTOM: AtomicI32 = AtomicI32::new(0);
    static HOVER: AtomicBool = AtomicBool::new(false);
    static PRESSED: AtomicBool = AtomicBool::new(false);
    static PREVIOUS: AtomicIsize = AtomicIsize::new(0);
    static CTX: OnceLock<egui::Context> = OnceLock::new();

    pub fn set_button(rect: Option<[i32; 4]>) {
        let [l, t, r, b] = rect.unwrap_or([1, 0, 0, 0]);
        LEFT.store(l, Relaxed);
        TOP.store(t, Relaxed);
        RIGHT.store(r, Relaxed);
        BOTTOM.store(b, Relaxed);
    }

    pub fn hovered() -> bool {
        HOVER.load(Relaxed)
    }

    fn set_hover(on: bool) {
        if HOVER.swap(on, Relaxed) != on
            && let Some(ctx) = CTX.get()
        {
            ctx.request_repaint();
        }
    }

    /// Puts this module's procedure in front of winit's, once.
    pub fn install(window: &Window, ctx: &egui::Context) {
        if CTX.get().is_some() {
            return;
        }
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return;
        };
        let _ = CTX.set(ctx.clone());
        let hwnd = handle.hwnd.get() as HWND;
        // SAFETY: `hwnd` is the live window, on the thread that owns it.
        // The previous procedure is stored before any message can reach
        // ours, since messages are delivered on this same thread.
        unsafe {
            let previous = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, procedure as *const () as isize);
            PREVIOUS.store(previous, Relaxed);
            // The window's shadow, which it has with no frame of its own
            // only when some of the system's reaches into it; the app draws
            // over that. Then the frame is measured again, by this module.
            let margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 1,
            };
            DwmExtendFrameIntoClientArea(hwnd, &margins);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            );
        }
        clear_taskbar(hwnd);
    }

    /// Keeps a window that opens larger than its monitor has room for off
    /// the taskbar: eframe holds it to the whole monitor, and Windows takes
    /// one that covers it for full screen, with the taskbar behind it.
    fn clear_taskbar(hwnd: HWND) {
        // SAFETY: `hwnd` is the live window, and both structures are ours
        // to write, with the size the second one asks for set.
        unsafe {
            let mut at: RECT = std::mem::zeroed();
            let mut monitor: MONITORINFO = std::mem::zeroed();
            monitor.cbSize = size_of::<MONITORINFO>() as u32;
            let on = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            if IsZoomed(hwnd) != 0
                || GetWindowRect(hwnd, &mut at) == 0
                || GetMonitorInfoW(on, &mut monitor) == 0
            {
                return;
            }
            let room = monitor.rcWork;
            let width = (at.right - at.left).min(room.right - room.left);
            let height = (at.bottom - at.top).min(room.bottom - room.top);
            let left = at.left.clamp(room.left, room.right - width);
            let top = at.top.clamp(room.top, room.bottom - height);
            if (left, top, left + width, top + height) != (at.left, at.top, at.right, at.bottom) {
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    left,
                    top,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
        }
    }

    /// Whether a point in screen coordinates (as `lparam` carries it) is
    /// on the button.
    fn over(hwnd: HWND, lparam: LPARAM) -> bool {
        let mut at = POINT {
            x: i32::from((lparam & 0xFFFF) as u16 as i16),
            y: i32::from(((lparam >> 16) & 0xFFFF) as u16 as i16),
        };
        // SAFETY: `hwnd` is the window this message is for, and `at` is a
        // valid POINT for the call to write.
        if unsafe { ScreenToClient(hwnd, &mut at) } == 0 {
            return false;
        }
        at.x >= LEFT.load(Relaxed)
            && at.x < RIGHT.load(Relaxed)
            && at.y >= TOP.load(Relaxed)
            && at.y < BOTTOM.load(Relaxed)
    }

    unsafe extern "system" fn procedure(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let on_button = wparam == HTMAXBUTTON as WPARAM;
        match message {
            WM_NCHITTEST if over(hwnd, lparam) => return HTMAXBUTTON as LRESULT,
            // The app's part is the whole window. winit leaves the frame a
            // row of pixels at the top, for the shadow, and Windows opens no
            // snap layouts from a window that has any frame there.
            // SAFETY: `hwnd` is the live window this message is for.
            WM_NCCALCSIZE if wparam != 0 && unsafe { IsZoomed(hwnd) } == 0 => return 0,
            WM_NCMOUSEMOVE => {
                set_hover(on_button);
                if on_button {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE | TME_NONCLIENT,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: `track` is a valid, sized structure for this
                    // live window.
                    unsafe { TrackMouseEvent(&mut track) };
                }
            }
            WM_NCMOUSELEAVE => {
                set_hover(false);
                PRESSED.store(false, Relaxed);
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if on_button => {
                PRESSED.store(true, Relaxed);
                return 0;
            }
            WM_NCLBUTTONUP if on_button => {
                if PRESSED.swap(false, Relaxed) {
                    // SAFETY: `hwnd` is live; the command is posted, so it
                    // runs after this message returns.
                    unsafe {
                        let command = if IsZoomed(hwnd) != 0 {
                            SC_RESTORE
                        } else {
                            SC_MAXIMIZE
                        };
                        PostMessageW(hwnd, WM_SYSCOMMAND, command as WPARAM, 0);
                    }
                }
                return 0;
            }
            _ => {}
        }
        // SAFETY: PREVIOUS holds winit's window procedure (or zero, which
        // is `None`), a valid WNDPROC for this window.
        unsafe {
            let previous: WNDPROC = std::mem::transmute(PREVIOUS.load(Relaxed));
            CallWindowProcW(previous, hwnd, message, wparam, lparam)
        }
    }
}
