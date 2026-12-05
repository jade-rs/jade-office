//! Raster images embedded in HTML clipboard fragments.

use std::fmt::Write;
use std::io::Cursor;

use image::{ImageFormat, ImageReader};

use super::{attribute, attribute_value, write_escaped};
use crate::word::clipboard::{decode_data_uri, ClipPicture};
use crate::word::page_fill::write_base64;

const MAX_DATA_URI_BYTES: usize = 32 * 1024 * 1024;
const MAX_PIXELS: u64 = 32_000_000;
const MAX_DISPLAY_SIZE: f64 = 32768.0;

fn bitmap_format(mime: &str) -> Option<ImageFormat> {
    match mime {
        "image/png" => Some(ImageFormat::Png),
        "image/jpeg" => Some(ImageFormat::Jpeg),
        "image/gif" => Some(ImageFormat::Gif),
        _ => None,
    }
}

fn pixels(value: &str, unitless: bool) -> Option<f64> {
    let value = value.trim();
    let (number, scale) = if let Some(pixels) = value.strip_suffix("px") {
        (pixels, 1.0)
    } else if let Some(points) = value.strip_suffix("pt") {
        (points, 4.0 / 3.0)
    } else if unitless {
        (value, 1.0)
    } else {
        return None;
    };
    let size = number.trim().parse::<f64>().ok()? * scale;
    (size > 0.0 && size <= MAX_DISPLAY_SIZE).then_some(size)
}

pub(super) fn read(tag: &str) -> Option<ClipPicture> {
    let src = attribute_value(tag, "src")?;
    let src = src.trim();
    if src.len() > MAX_DATA_URI_BYTES {
        return None;
    }
    let (header, _) = src.strip_prefix("data:")?.split_once(',')?;
    let format = bitmap_format(header.strip_suffix(";base64")?)?;
    let (mime, bytes) = decode_data_uri(src)?;
    // Inspect the header without allocating decoded pixels.
    let (pixel_width, pixel_height) = ImageReader::with_format(Cursor::new(&bytes), format)
        .into_dimensions()
        .ok()?;
    if pixel_width == 0
        || pixel_height == 0
        || u64::from(pixel_width) * u64::from(pixel_height) > MAX_PIXELS
    {
        return None;
    }

    let style = attribute_value(tag, "style");
    let dimension = |name: &str| {
        style
            .as_deref()
            .and_then(|style| {
                style
                    .split(';')
                    .filter_map(|entry| entry.split_once(':'))
                    .rfind(|(key, _)| key.trim().eq_ignore_ascii_case(name))
            })
            .and_then(|(_, value)| pixels(value.trim().trim_end_matches("!important"), false))
            .or_else(|| attribute_value(tag, name).and_then(|value| pixels(&value, true)))
    };
    let (natural_width, natural_height) = (f64::from(pixel_width), f64::from(pixel_height));
    let (width, height) = match (dimension("width"), dimension("height")) {
        (Some(width), Some(height)) => (width, height),
        (Some(width), None) => (width, width * natural_height / natural_width),
        (None, Some(height)) => (height * natural_width / natural_height, height),
        (None, None) => (natural_width, natural_height),
    };
    let scale = (MAX_DISPLAY_SIZE / width.max(height)).min(1.0);
    Some(ClipPicture {
        mime,
        bytes,
        width: width * scale,
        height: height * scale,
        title: attribute(tag, "title"),
        description: attribute(tag, "alt"),
        ..ClipPicture::default()
    })
}

pub(super) fn can_export(picture: &ClipPicture) -> bool {
    bitmap_format(&picture.mime).is_some()
        && !picture.bytes.is_empty()
        && "data:;base64,".len() + picture.mime.len() + picture.bytes.len().div_ceil(3) * 4
            <= MAX_DATA_URI_BYTES
}

pub(super) fn write(picture: &ClipPicture, html: &mut String) {
    html.push_str("<img src=\"data:");
    html.push_str(&picture.mime);
    html.push_str(";base64,");
    write_base64(html, &picture.bytes);
    html.push('"');
    if picture.width.is_finite() && picture.width > 0.0 {
        let _ = write!(html, " width=\"{}\"", picture.width);
    }
    if picture.height.is_finite() && picture.height > 0.0 {
        let _ = write!(html, " height=\"{}\"", picture.height);
    }
    if let Some(title) = &picture.title {
        html.push_str(" title=\"");
        write_escaped(html, title, false);
        html.push('"');
    }
    if let Some(description) = &picture.description {
        html.push_str(" alt=\"");
        write_escaped(html, description, false);
        html.push('"');
    }
    html.push('>');
}
