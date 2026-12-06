use tiny_skia::{Mask, Pixmap, Transform};

mod quarter_turn;

// Larger surfaces use tiny-skia's tiled rasterizer, which rebases each tile's
// transform. Keep this path within the untiled rasterizer's coordinate range.
const MAX_COORDINATE: f32 = 8191.0;
const MIN_PIXELS: usize = 4096;
const BYTE_TO_UNIT: f32 = 1.0 / 255.0;

/// For an axis-aligned resize, compute the horizontal sample positions once
/// for all rows. Use tiny-skia's bilinear weights, coverage and source-over
/// rounding so the same image can move between the two drawing paths.
pub(super) fn draw(
    destination: &mut Pixmap,
    source: &Pixmap,
    transform: Transform,
    opacity: f32,
    mask: Option<&Mask>,
) -> bool {
    if destination.width() as f32 > MAX_COORDINATE
        || destination.height() as f32 > MAX_COORDINATE
        || !(0.0..=1.0).contains(&opacity)
    {
        return false;
    }
    if transform.has_skew() {
        return quarter_turn::draw(destination, source, transform, opacity, mask);
    }
    if transform.sx <= 0.0 || transform.sy <= 0.0 || (transform.sx == 1.0 && transform.sy == 1.0) {
        return false;
    }
    let width = destination.width() as usize;
    let height = destination.height() as usize;
    let edges = [
        transform.tx,
        transform.ty,
        source.width() as f32 * transform.sx + transform.tx,
        source.height() as f32 * transform.sy + transform.ty,
    ];
    if !edges.iter().all(|edge| edge.abs() <= MAX_COORDINATE) {
        return false;
    }
    // The non-antialiased pixmap outline uses 26.6 fixed-point coordinates.
    let [left, top, right, bottom] = pixel_bounds(edges.map(fixed_edge), width, height);
    if (right - left) * (bottom - top) < MIN_PIXELS {
        return false;
    }
    let Some(inverse) = transform.invert() else {
        return false;
    };
    let columns = (left..right)
        .map(|x| Sample::at(x, inverse.sx, inverse.tx, source.width()))
        .collect::<Vec<_>>();
    let source_width = source.width() as usize;
    let source_height = source.height();
    let source = source.data().as_chunks::<4>().0;
    let destination = destination.data_mut().as_chunks_mut::<4>().0;
    for y in top..bottom {
        let row = Sample::at(y, inverse.sy, inverse.ty, source_height);
        let [upper, lower] = row
            .indices
            .map(|row| &source[row * source_width..][..source_width]);
        let [top_weight, bottom_weight] = row.weights;
        let start = width * y + left;
        let end = start + columns.len();
        let coverage = mask.map(|mask| &mask.data()[start..end]);
        for (column_index, (column, target)) in
            columns.iter().zip(&mut destination[start..end]).enumerate()
        {
            let coverage =
                coverage.map_or(1.0, |coverage| f32::from(coverage[column_index]) / 255.0);
            if coverage == 0.0 {
                continue;
            }
            let [left, right] = column.indices;
            let [left_weight, right_weight] = column.weights;
            blend(
                target,
                [upper[left], upper[right], lower[left], lower[right]],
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
    true
}

fn fixed_edge(edge: f32) -> i32 {
    (edge * 64.0) as i32
}

fn pixel_bounds(edges: [i32; 4], width: usize, height: usize) -> [usize; 4] {
    let pixel_edge = |edge: i32, limit: usize| (((edge + 32) >> 6).max(0) as usize).min(limit);
    [
        pixel_edge(edges[0], width),
        pixel_edge(edges[1], height),
        pixel_edge(edges[2], width),
        pixel_edge(edges[3], height),
    ]
}

#[derive(Clone, Copy)]
struct Sample {
    indices: [usize; 2],
    weights: [f32; 2],
}

impl Sample {
    fn at(pixel: usize, scale: f32, offset: f32, extent: u32) -> Self {
        Self::new((pixel as f32 + 0.5) * scale + offset, extent)
    }

    fn new(position: f32, extent: u32) -> Self {
        let centered = position + 0.5;
        let fraction = centered - centered.floor();
        let first = position - 0.5;
        let upper_bound = f32::from_bits((extent as f32).to_bits() - 1);
        Self {
            indices: [first, first + 1.0].map(|position| position.clamp(0.0, upper_bound) as usize),
            weights: [1.0 - fraction, fraction],
        }
    }
}

#[inline]
fn blend(
    destination: &mut [u8; 4],
    pixels: [[u8; 4]; 4],
    weights: [f32; 4],
    opacity: f32,
    coverage: f32,
) {
    let sample: [f32; 4] = std::array::from_fn(|channel| {
        let upper_left = f32::from(pixels[0][channel]) * BYTE_TO_UNIT * weights[0];
        let upper_right = f32::from(pixels[1][channel]) * BYTE_TO_UNIT * weights[1];
        let lower_left = f32::from(pixels[2][channel]) * BYTE_TO_UNIT * weights[2];
        let lower_right = f32::from(pixels[3][channel]) * BYTE_TO_UNIT * weights[3];
        (upper_left + upper_right + lower_left + lower_right) * opacity * coverage
    });
    let open_alpha = 1.0 - sample[3];
    for (channel, sample) in destination.iter_mut().zip(sample) {
        let value = f32::from(*channel) * BYTE_TO_UNIT * open_alpha + sample;
        *channel = (value.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8;
    }
}
