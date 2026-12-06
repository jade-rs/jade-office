use super::{MAX_COORDINATE, MIN_PIXELS, Sample, blend, fixed_edge, pixel_bounds};
use tiny_skia::{FillRule, Mask, PathBuilder, Pixmap, Point, Rect, Transform};

const STRIP_COLUMNS: usize = 16;

static COVERAGE: [f32; 256] = {
    let mut coverage = [0.; 256];
    let mut byte = 0;
    while byte < coverage.len() {
        coverage[byte] = byte as f32 / 255.;
        byte += 1;
    }
    coverage
};

struct Column {
    source_x: f32,
    source_y: f32,
    shared_y: Option<Sample>,
}

/// A quarter turn exchanges the axes. Small residual terms can survive the
/// rotation matrix, so only share a coordinate if both ends of its row or
/// column round to the same value. The intervening values are monotone.
pub(super) fn draw(
    destination: &mut Pixmap,
    source: &Pixmap,
    transform: Transform,
    opacity: f32,
    mask: Option<&Mask>,
) -> bool {
    if opacity == 1.0 && mostly_uniform(source) {
        draw_in::<true>(destination, source, transform, opacity, mask)
    } else {
        draw_in::<false>(destination, source, transform, opacity, mask)
    }
}

/// Sample a grid before enabling the per-pixel shortcut on a source image.
fn mostly_uniform(source: &Pixmap) -> bool {
    let width = source.width() as usize;
    let height = source.height() as usize;
    if width < 16 || height < 16 {
        return false;
    }
    let dx = (width - 2) / 8;
    let dy = (height - 2) / 8;
    let pixels = source.data().as_chunks::<4>().0;
    let mut uniform = 0;
    for y in 0..8 {
        for x in 0..8 {
            let i = y * dy * width + x * dx;
            let first = pixels[i];
            uniform += usize::from(
                first[3] == 255
                    && first == pixels[i + 1]
                    && first == pixels[i + width]
                    && first == pixels[i + width + 1],
            );
        }
    }
    uniform >= 48
}

fn draw_in<const UNIFORM: bool>(
    destination: &mut Pixmap,
    source: &Pixmap,
    transform: Transform,
    opacity: f32,
    mask: Option<&Mask>,
) -> bool {
    let source_width = source.width();
    let source_height = source.height();
    let width = destination.width() as usize;
    let height = destination.height() as usize;
    let rect = Rect::from_xywh(0.0, 0.0, source_width as f32, source_height as f32).unwrap();
    let mut corners = [
        Point::from_xy(rect.left(), rect.top()),
        Point::from_xy(rect.right(), rect.top()),
        Point::from_xy(rect.left(), rect.bottom()),
        Point::from_xy(rect.right(), rect.bottom()),
    ];
    transform.map_points(&mut corners);
    if !corners
        .iter()
        .all(|point| point.x.abs() <= MAX_COORDINATE && point.y.abs() <= MAX_COORDINATE)
    {
        return false;
    }
    let [a, b, c, d] = corners.map(|point| [fixed_edge(point.x), fixed_edge(point.y)]);
    if a[0] != b[0] || c[0] != d[0] || a[1] != c[1] || b[1] != d[1] {
        return false;
    }
    let [left, top, right, bottom] = pixel_bounds(
        [
            a[0].min(c[0]),
            a[1].min(b[1]),
            a[0].max(c[0]),
            a[1].max(b[1]),
        ],
        width,
        height,
    );
    if (right - left) * (bottom - top) < MIN_PIXELS {
        return false;
    }
    let Some(inverse) = transform.invert() else {
        return false;
    };
    // With residual skew the clipper may intersect a side before quantizing
    // it. Use the original scan converter for coverage in that case.
    let (left, top, right, bottom, outline) = if transform.sx != 0.0 || transform.sy != 0.0 {
        let Some(mut outline) = Mask::new(destination.width(), destination.height()) else {
            return false;
        };
        outline.fill_path(
            &PathBuilder::from_rect(rect),
            FillRule::Winding,
            false,
            transform,
        );
        (
            left.saturating_sub(1),
            top.saturating_sub(1),
            (right + 1).min(width),
            (bottom + 1).min(height),
            Some(outline),
        )
    } else {
        (left, top, right, bottom, None)
    };

    let source_y_at_row = |row| (row as f32 + 0.5) * inverse.sy + inverse.ty;
    let first_y = source_y_at_row(top);
    let last_y = source_y_at_row(bottom - 1);
    let columns: Vec<_> = (left..right)
        .map(|column| {
            let x = column as f32 + 0.5;
            let source_y = x * inverse.ky;
            let initial = source_y + first_y;
            Column {
                source_x: x * inverse.sx,
                source_y,
                shared_y: (initial == source_y + last_y)
                    .then(|| Sample::new(initial, source_height)),
            }
        })
        .collect();
    let source_pixels = source.data().as_chunks::<4>().0;
    let destination = destination.data_mut().as_chunks_mut::<4>().0;
    // Short destination strips keep nearby source rows in cache. Their
    // shorter span also lets more rows reuse a single source x sample.
    for (strip, columns) in columns.chunks(STRIP_COLUMNS).enumerate() {
        let first_x = columns[0].source_x;
        let last_x = columns[columns.len() - 1].source_x;
        let strip_left = left + strip * STRIP_COLUMNS;
        for row in top..bottom {
            let source_x = (row as f32 + 0.5) * inverse.kx + inverse.tx;
            let source_y = source_y_at_row(row);
            let initial = first_x + source_x;
            let shared_x =
                (initial == last_x + source_x).then(|| Sample::new(initial, source_width));
            let start = width * row + strip_left;
            let end = start + columns.len();
            let clip = mask.map(|mask| &mask.data()[start..end]);
            let outline = outline.as_ref().map(|mask| &mask.data()[start..end]);
            for (index, (column, target)) in
                columns.iter().zip(&mut destination[start..end]).enumerate()
            {
                if outline.is_some_and(|outline| outline[index] == 0) {
                    continue;
                }
                let coverage = clip.map_or(1.0, |clip| COVERAGE[usize::from(clip[index])]);
                if coverage == 0.0 {
                    continue;
                }
                let horizontal = shared_x
                    .unwrap_or_else(|| Sample::new(column.source_x + source_x, source_width));
                let vertical = column
                    .shared_y
                    .unwrap_or_else(|| Sample::new(column.source_y + source_y, source_height));
                let [left, right] = horizontal.indices;
                let [upper, lower] = vertical.indices.map(|row| row * source_width as usize);
                let [left_weight, right_weight] = horizontal.weights;
                let [top_weight, bottom_weight] = vertical.weights;
                let pixels = [
                    source_pixels[upper + left],
                    source_pixels[upper + right],
                    source_pixels[lower + left],
                    source_pixels[lower + right],
                ];
                // Equal opaque samples with full coverage round to the same
                // bytes. Interpolation error is far below half a byte.
                if UNIFORM
                    && coverage == 1.0
                    && pixels[0][3] == 255
                    && pixels[0] == pixels[1]
                    && pixels[0] == pixels[2]
                    && pixels[0] == pixels[3]
                {
                    *target = pixels[0];
                    continue;
                }
                blend(
                    target,
                    pixels,
                    [
                        left_weight * top_weight,
                        right_weight * top_weight,
                        left_weight * bottom_weight,
                        right_weight * bottom_weight,
                    ],
                    opacity,
                    coverage,
                );
            }
        }
    }
    true
}
