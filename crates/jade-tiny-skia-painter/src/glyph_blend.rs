//! Exact source-over blending of glyph coverage in groups of eight pixels.

use core::arch::aarch64::{
    uint8x8_t, uint8x8x4_t, vaddq_u16, vdup_n_u8, vdupq_n_u16, vld1_u8, vld4_u8, vmull_u8,
    vqadd_u8, vshrn_n_u16, vshrq_n_u16, vst4_u8, vsub_u8,
};

/// Blends every complete group of eight RGBA pixels and returns the number of pixels blended.
#[inline]
pub(super) fn blend_rows(pixels: &mut [[u8; 4]], alphas: &[u8], source: [u8; 4]) -> usize {
    let length = pixels.len().min(alphas.len()) / 8 * 8;
    if length == 0 {
        return 0;
    }
    // SAFETY: The module is compiled only when NEON is available.
    let (source, opaque) = unsafe { (source.map(|channel| vdup_n_u8(channel)), vdup_n_u8(255)) };
    for (pixels, coverage) in pixels[..length]
        .chunks_exact_mut(8)
        .zip(alphas.chunks_exact(8))
    {
        let output = pixels.as_mut_ptr().cast::<u8>();
        // SAFETY: The slices hold eight coverage bytes and eight interleaved RGBA pixels.
        unsafe {
            let coverage = vld1_u8(coverage.as_ptr());
            let under = vld4_u8(output);
            let keep = vsub_u8(opaque, scale(source[3], coverage));
            let blend = |color, previous| vqadd_u8(scale(color, coverage), scale(previous, keep));
            vst4_u8(
                output,
                uint8x8x4_t(
                    blend(source[0], under.0),
                    blend(source[1], under.1),
                    blend(source[2], under.2),
                    blend(source[3], under.3),
                ),
            );
        }
    }
    length
}

#[inline]
#[target_feature(enable = "neon")]
fn scale(a: uint8x8_t, b: uint8x8_t) -> uint8x8_t {
    let product = vaddq_u16(vmull_u8(a, b), vdupq_n_u16(128));
    vshrn_n_u16::<8>(vaddq_u16(product, vshrq_n_u16::<8>(product)))
}

#[cfg(test)]
mod tests {
    use super::blend_rows;
    use crate::BlendTable;

    #[test]
    fn complete_groups_match_scalar_blending_and_keep_the_tail() {
        for &(source, paper) in &[
            ([0, 0, 0, 255], [255; 4]),
            ([20, 48, 70, 220], [255; 4]),
            ([95, 64, 1, 128], [0; 4]),
        ] {
            let table = BlendTable::new(source, paper);
            for width in 0..40 {
                let mut pixels = (0..width)
                    .map(|i| match i % 3 {
                        0 => paper,
                        1 => [0; 4],
                        _ => [90, 35, 124, 188],
                    })
                    .collect::<Vec<_>>();
                let coverage = (0..width).map(|i| (i * 37) as u8).collect::<Vec<_>>();
                let mut expected = pixels.clone();
                let done = blend_rows(&mut pixels, &coverage, source);
                assert_eq!(done, width / 8 * 8);
                for (pixel, alpha) in expected[..done].iter_mut().zip(&coverage) {
                    table.blend(pixel, *alpha);
                }
                assert_eq!(pixels, expected);
            }
        }
    }
}
