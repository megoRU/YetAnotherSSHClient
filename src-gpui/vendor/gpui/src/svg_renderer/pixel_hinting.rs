use super::{MAX_SVG_PIXMAP_SIZE, SMOOTH_SVG_SCALE_FACTOR};
use crate::util::round_half_toward_zero;
use resvg::tiny_skia::{FillRule, Paint, Path, PathBuilder, PathSegment, Pixmap, Point, Transform};

/// Paint flat, solid-color icons with their straight strokes fitted to the device grid.
/// Keep supersampling for edges that need antialiasing and leave other SVGs to resvg.
pub(super) fn render(tree: &usvg::Tree, side: i32) -> Option<Pixmap> {
    let size = tree.size();
    let root = tree.root();
    if size.width() != size.height() || side as f32 > MAX_SVG_PIXMAP_SIZE || root.should_isolate() {
        return None;
    }

    let mut pixmap = Pixmap::new(side.try_into().ok()?, side.try_into().ok()?)?;
    let raster_scale = side as f32 / size.width();
    let device_scale = raster_scale / SMOOTH_SVG_SCALE_FACTOR;
    let transform = Transform::from_scale(raster_scale, raster_scale);

    for node in root.children() {
        let usvg::Node::Path(path) = node else {
            return None;
        };
        if !path.is_visible() {
            continue;
        }
        if !path.abs_transform().is_identity()
            || path.paint_order() != usvg::PaintOrder::FillAndStroke
        {
            return None;
        }

        let stroke = path.stroke();
        let fitted = stroke.and_then(|stroke| {
            if stroke.dasharray().is_some() {
                return None;
            }
            fit_stroke(path.data(), stroke.width().get(), device_scale)
        });
        let geometry = fitted
            .as_ref()
            .map_or_else(|| path.data(), |(path, _)| path);
        let mut paint = Paint {
            anti_alias: path.rendering_mode().use_shape_antialiasing(),
            ..Paint::default()
        };

        if let Some(fill) = path.fill() {
            let usvg::Paint::Color(color) = fill.paint() else {
                return None;
            };
            paint.set_color_rgba8(color.red, color.green, color.blue, fill.opacity().to_u8());
            let rule = match fill.rule() {
                usvg::FillRule::NonZero => FillRule::Winding,
                usvg::FillRule::EvenOdd => FillRule::EvenOdd,
            };
            pixmap.fill_path(geometry, &paint, rule, transform, None);
        }
        if let Some(stroke) = stroke {
            let usvg::Paint::Color(color) = stroke.paint() else {
                return None;
            };
            paint.set_color_rgba8(color.red, color.green, color.blue, stroke.opacity().to_u8());
            let mut style = stroke.to_tiny_skia();
            if let Some((_, width)) = &fitted {
                style.width = *width;
            }
            pixmap.stroke_path(geometry, &paint, &style, transform, None);
        }
    }

    Some(pixmap)
}

fn fit_stroke(path: &Path, width: f32, scale: f32) -> Option<(Path, f32)> {
    let mut verticals = Vec::new();
    let mut horizontals = Vec::new();
    let mut previous = Point::default();
    let mut segments = path.segments();
    segments.set_auto_close(true);
    for segment in segments {
        let end = match segment {
            PathSegment::LineTo(end) => {
                if previous.x == end.x && (previous.y - end.y).abs() * scale >= 1.0 {
                    verticals.push(end.x);
                }
                if previous.y == end.y && (previous.x - end.x).abs() * scale >= 1.0 {
                    horizontals.push(end.y);
                }
                end
            }
            PathSegment::MoveTo(end)
            | PathSegment::QuadTo(_, end)
            | PathSegment::CubicTo(_, _, end) => end,
            PathSegment::Close => continue,
        };
        previous = end;
    }

    if verticals.is_empty() && horizontals.is_empty() {
        return None;
    }

    let device_width = round_half_toward_zero(width * scale).max(1.0);
    let half_width = device_width / 2.0;
    let snap_axis =
        |value| (round_half_toward_zero(value * scale - half_width) + half_width) / scale;
    // Keep the control points of connected curves aligned with the adjusted straight segments.
    let snap = |p: Point| Point {
        x: if verticals.contains(&p.x) {
            snap_axis(p.x)
        } else {
            p.x
        },
        y: if horizontals.contains(&p.y) {
            snap_axis(p.y)
        } else {
            p.y
        },
    };

    let mut fitted = PathBuilder::new();
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                let p = snap(p);
                fitted.move_to(p.x, p.y);
            }
            PathSegment::LineTo(p) => {
                let p = snap(p);
                fitted.line_to(p.x, p.y);
            }
            PathSegment::QuadTo(control, p) => {
                let (control, p) = (snap(control), snap(p));
                fitted.quad_to(control.x, control.y, p.x, p.y);
            }
            PathSegment::CubicTo(first, second, p) => {
                let (first, second, p) = (snap(first), snap(second), snap(p));
                fitted.cubic_to(first.x, first.y, second.x, second.y, p.x, p.y);
            }
            PathSegment::Close => fitted.close(),
        }
    }

    Some((fitted.finish()?, device_width / scale))
}
