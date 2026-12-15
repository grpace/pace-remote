//! Continuous corners on everything the app draws (`brand/README.md`,
//! "Continuous Corners"). egui rounds a rectangle with circles, so one pass
//! over each frame's shapes redraws the rounded ones on the kit's curve.
//! No widget has to know, egui's own popups and windows included.

use eframe::egui::{
    self, Color32, Pos2, Shape, StrokeKind,
    emath::GuiRounding as _,
    epaint::{ColorMode, PathShape, PathStroke, RectShape},
};
use pace_brand::corner;

pub struct Continuous;

impl egui::Plugin for Continuous {
    fn debug_name(&self) -> &'static str {
        "continuous corners"
    }

    fn output_hook(&mut self, _ctx: &egui::Context, output: &mut egui::FullOutput) {
        let ppp = output.pixels_per_point;
        for clipped in &mut output.shapes {
            soften(&mut clipped.shape, ppp);
        }
    }
}

fn soften(shape: &mut Shape, ppp: f32) {
    match shape {
        Shape::Vec(shapes) => shapes.iter_mut().for_each(|s| soften(s, ppp)),
        Shape::Rect(rect) => {
            if let Some(path) = outlined(rect, ppp) {
                *shape = Shape::Path(path);
            }
        }
        _ => {}
    }
}

/// The rectangle as a path on the kit's curve, or `None` where egui's own
/// is right: no corner of 8 or more, a fully round shape, a shadow's blur,
/// a texture, a rotation, or a stroke centered on the edge.
fn outlined(shape: &RectShape, ppp: f32) -> Option<PathShape> {
    let c = shape.corner_radius;
    let largest = c.nw.max(c.ne).max(c.se).max(c.sw) as f32;
    if largest < corner::FROM
        || shape.blur_width > 0.0
        || shape.brush.is_some()
        || shape.angle != 0.0
        || shape.stroke_kind == StrokeKind::Middle
    {
        return None;
    }
    if shape.fill == Color32::TRANSPARENT && shape.stroke.is_empty() {
        return None;
    }
    let mut rect = shape.rect;
    if !rect.is_finite() || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return None;
    }
    let short = rect.width().min(rect.height());
    if [c.nw, c.ne, c.se, c.sw]
        .iter()
        .all(|r| *r == 0 || *r as f32 >= short / 2.0)
    {
        return None;
    }
    // As egui's own rectangles are: on whole pixels, so an edge stays crisp.
    if shape.round_to_pixels != Some(false) {
        rect = rect.round_to_pixels(ppp);
    }
    // The path is the outer edge, as egui's is, and the stroke goes inside.
    let grow = match shape.stroke_kind {
        StrokeKind::Outside => shape.stroke.width,
        _ => 0.0,
    };
    let rect = rect.expand(grow);
    let radius = |r: u8| if r == 0 { 0.0 } else { r as f32 + grow };
    let points = corner::outline(
        [rect.min.x, rect.min.y],
        [rect.max.x, rect.max.y],
        [radius(c.nw), radius(c.ne), radius(c.se), radius(c.sw)],
        ppp,
    )
    .into_iter()
    .map(|[x, y]| Pos2::new(x, y))
    .collect();
    Some(PathShape {
        points,
        closed: true,
        fill: shape.fill,
        stroke: PathStroke {
            width: shape.stroke.width,
            color: ColorMode::Solid(shape.stroke.color),
            kind: StrokeKind::Inside,
        },
    })
}
