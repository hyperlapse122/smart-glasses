use super::{invalid, sanitize_local_hub_text};
use crate::{CompanionSession, G2ImageTile, Result, g2_page_tiles};
use ::png::{BitDepth, ColorType, DecodeOptions, Decoder, Encoder, Transformations};
use base64::{Engine, engine::general_purpose::STANDARD};
use even_protocol::{crc::crc32_ieee_default, g2::image};
use flate2::{Decompress, FlushDecompress, Status};
use serde_json::json;
use std::io::Cursor;

const MAX_PIXELS: u64 = 4096 * 4096;
const MAX_IMAGE_INPUT: usize = 2 * 1024 * 1024;
const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum LocalHubImageInput {
    Argb {
        width: u32,
        height: u32,
        pixels: Vec<u32>,
    },
    Rgba {
        width: u32,
        height: u32,
        bytes: Vec<u8>,
    },
    Png {
        bytes: Vec<u8>,
    },
    Bmp {
        width: u32,
        height: u32,
        bytes: Vec<u8>,
    },
    Tile {
        tile: G2ImageTile,
    },
}

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubDecodedPng {
    pub width: u32,
    pub height: u32,
    pub color_type: u8,
    pub rgba: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubRawImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
    pub rgba: Vec<u8>,
}

#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct LocalHubPreparedImage {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub preview_png: Vec<u8>,
    pub preview_data_uri: String,
    pub tiles: Vec<G2ImageTile>,
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn decode_local_hub_png(bytes: Vec<u8>) -> Result<LocalHubDecodedPng> {
    let mut options = DecodeOptions::default();
    options.set_ignore_text_chunk(true);
    options.set_ignore_iccp_chunk(true);
    let mut decoder = Decoder::new_with_options(Cursor::new(&bytes), options);
    let header = decoder.read_header_info().map_err(invalid)?;
    let (width, height, color, depth) = (
        header.width,
        header.height,
        header.color_type,
        header.bit_depth,
    );
    let count = pixel_count(width, height)?;
    if header.interlaced {
        return Err(invalid("interlaced PNG is unsupported"));
    }
    if color != ColorType::Indexed {
        decoder.set_transformations(Transformations::EXPAND | Transformations::STRIP_16);
    }
    let mut reader = decoder.read_info().map_err(invalid)?;
    let palette = reader.info().palette.clone();
    let transparency = reader.info().trns.clone();
    // The high-level decoder can discard scanline bytes past the declared image.
    // Check the full deflate stream and checksum with a fixed scratch buffer first.
    let row = (width as usize * color.samples() * depth as usize).div_ceil(8);
    verify_png_stream(&bytes, (row + 1) * height as usize)?;

    let size = reader
        .output_buffer_size()
        .ok_or_else(|| invalid("PNG output is too large"))?;
    let mut pixels = vec![0; size];
    let decoded = reader.next_frame(&mut pixels).map_err(invalid)?;
    reader.finish().map_err(invalid)?;
    if (decoded.width, decoded.height) != (width, height) {
        return Err(invalid(
            "PNG first frame does not match the declared image size",
        ));
    }
    let rgba = if color == ColorType::Indexed {
        let palette = palette
            .as_deref()
            .ok_or_else(|| invalid("PNG palette image is missing PLTE"))?;
        if palette.is_empty() || palette.len() > 768 || palette.len() % 3 != 0 {
            return Err(invalid("invalid PNG PLTE"));
        }
        expand_indexed(
            &pixels,
            width as usize,
            depth as usize,
            palette,
            transparency.as_deref().unwrap_or_default(),
        )?
    } else if decoded.color_type == ColorType::Rgba {
        pixels
    } else {
        let mut rgba = Vec::with_capacity(count * 4);
        for pixel in pixels.chunks_exact(decoded.color_type.samples()) {
            let sample = match decoded.color_type {
                ColorType::Grayscale => [pixel[0], pixel[0], pixel[0], 255],
                ColorType::GrayscaleAlpha => [pixel[0], pixel[0], pixel[0], pixel[1]],
                ColorType::Rgb => [pixel[0], pixel[1], pixel[2], 255],
                _ => return Err(invalid("unexpected PNG output color type")),
            };
            rgba.extend_from_slice(&sample);
        }
        rgba
    };
    Ok(LocalHubDecodedPng {
        width,
        height,
        color_type: color as u8,
        rgba,
    })
}

fn expand_indexed(
    pixels: &[u8],
    width: usize,
    depth: usize,
    palette: &[u8],
    transparency: &[u8],
) -> Result<Vec<u8>> {
    let stride = (width * depth).div_ceil(8);
    let mask = ((1_u16 << depth) - 1) as u8;
    let mut rgba = Vec::with_capacity(width * (pixels.len() / stride) * 4);
    for row in pixels.chunks_exact(stride) {
        for x in 0..width {
            let bit = x * depth;
            let index = usize::from((row[bit / 8] >> (8 - depth - bit % 8)) & mask);
            let rgb = palette
                .get(index * 3..index * 3 + 3)
                .ok_or_else(|| invalid(format!("PNG palette index {index} out of range")))?;
            rgba.extend_from_slice(rgb);
            rgba.push(transparency.get(index).copied().unwrap_or(255));
        }
    }
    Ok(rgba)
}

fn verify_png_stream(mut bytes: &[u8], expected: usize) -> Result<()> {
    bytes = bytes
        .strip_prefix(SIGNATURE)
        .ok_or_else(|| invalid("invalid PNG signature"))?;
    let mut compressed = Vec::new();
    loop {
        let Some([a, b, c, d, kind @ ..]) = bytes.get(..8) else {
            return Err(invalid("truncated PNG chunk"));
        };
        let len = u32::from_be_bytes([*a, *b, *c, *d]) as usize;
        let end = len
            .checked_add(8)
            .filter(|end| *end <= bytes.len().saturating_sub(4))
            .ok_or_else(|| invalid("truncated PNG chunk"))?;
        let crc = u32::from_be_bytes(bytes[end..end + 4].try_into().unwrap());
        if crc32_ieee_default(&bytes[4..end]) != crc {
            return Err(invalid("PNG chunk CRC mismatch"));
        }
        match kind {
            b"PLTE" if len == 0 || len > 768 || !len.is_multiple_of(3) => {
                return Err(invalid("invalid PNG PLTE"));
            }
            b"IDAT" => compressed.extend_from_slice(&bytes[8..end]),
            b"IEND" => break,
            _ => {}
        }
        bytes = &bytes[end + 4..];
    }

    let mut zlib = Decompress::new(true);
    let mut scratch = [0; 8192];
    loop {
        let (read, written) = (zlib.total_in(), zlib.total_out());
        let available = (expected - written as usize + 1).min(scratch.len());
        let status = zlib
            .decompress(
                &compressed[read as usize..],
                &mut scratch[..available],
                FlushDecompress::None,
            )
            .map_err(|error| invalid(format!("invalid PNG deflate data: {error}")))?;
        if zlib.total_out() > expected as u64 {
            return Err(invalid(format!(
                "PNG pixel data inflates beyond the {expected} bytes its header declares"
            )));
        }
        if status == Status::StreamEnd {
            if zlib.total_out() != expected as u64 {
                return Err(invalid("truncated PNG pixel data"));
            }
            return Ok(());
        }
        if (zlib.total_in(), zlib.total_out()) == (read, written) {
            return Err(invalid("invalid PNG deflate data: unexpected EOF"));
        }
    }
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn encode_local_hub_png_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Result<Vec<u8>> {
    encode(width, height, ColorType::Rgba, &rgba)
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn encode_local_hub_png_argb(width: u32, height: u32, pixels: Vec<u32>) -> Result<Vec<u8>> {
    let image = from_argb(width, height, pixels)?;
    encode(width, height, ColorType::Rgba, &image.rgba)
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn encode_local_hub_tile_png(tile: G2ImageTile) -> Result<Vec<u8>> {
    let rgba = decode_bmp(&tile.bmp, tile.width, tile.height)?;
    encode(tile.width, tile.height, ColorType::Rgba, &rgba)
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_png_data_uri(png: Vec<u8>) -> String {
    format!("data:image/png;base64,{}", STANDARD.encode(png))
}

fn encode(width: u32, height: u32, color: ColorType, bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() != pixel_count(width, height)? * color.samples() {
        return Err(invalid("PNG pixel buffer length mismatch"));
    }
    let mut png = Vec::new();
    let mut encoder = Encoder::new(&mut png, width, height);
    encoder.set_color(color);
    encoder.set_depth(BitDepth::Eight);
    encoder.set_compression(::png::Compression::NoCompression);
    encoder.set_filter(::png::Filter::NoFilter);
    let mut writer = encoder.write_header().map_err(invalid)?;
    writer.write_image_data(bytes).map_err(invalid)?;
    writer.finish().map_err(invalid)?;
    Ok(png)
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn normalize_local_hub_image(input: LocalHubImageInput) -> Result<LocalHubRawImage> {
    match input {
        LocalHubImageInput::Argb {
            width,
            height,
            pixels,
        } => from_argb(width, height, pixels),
        LocalHubImageInput::Rgba {
            width,
            height,
            bytes,
        } => from_rgba(width, height, bytes),
        LocalHubImageInput::Png { bytes } => {
            let png = decode_local_hub_png(bytes)?;
            from_rgba(png.width, png.height, png.rgba)
        }
        LocalHubImageInput::Bmp {
            width,
            height,
            bytes,
        } => from_rgba(width, height, decode_bmp(&bytes, width, height)?),
        LocalHubImageInput::Tile { tile } => from_rgba(
            tile.width,
            tile.height,
            decode_bmp(&tile.bmp, tile.width, tile.height)?,
        ),
    }
}

fn pixel_count(width: u32, height: u32) -> Result<usize> {
    let count = u64::from(width) * u64::from(height);
    if !(1..=MAX_PIXELS).contains(&count) {
        return Err(invalid(format!("unsupported image size {width}x{height}")));
    }
    Ok(count as usize)
}

fn from_argb(width: u32, height: u32, mut pixels: Vec<u32>) -> Result<LocalHubRawImage> {
    let count = pixel_count(width, height)?;
    if pixels.len() < count {
        return Err(invalid("ARGB pixel buffer too small"));
    }
    pixels.truncate(count);
    let rgba = pixels
        .iter()
        .flat_map(|p| {
            let [a, r, g, b] = p.to_be_bytes();
            [r, g, b, if a == 0 { 0 } else { 255 }]
        })
        .collect();
    Ok(LocalHubRawImage {
        width,
        height,
        pixels,
        rgba,
    })
}

fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Result<LocalHubRawImage> {
    if rgba.len() != pixel_count(width, height)? * 4 {
        return Err(invalid("RGBA pixel buffer length mismatch"));
    }
    let pixels = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|s| u32::from_be_bytes([if s[3] == 0 { 0 } else { 255 }, s[0], s[1], s[2]]))
        .collect();
    Ok(LocalHubRawImage {
        width,
        height,
        pixels,
        rgba,
    })
}

fn decode_bmp(bmp: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    if bmp.len() < 118 || !bmp.starts_with(b"BM") {
        return Err(invalid("not an EvenHub BMP"));
    }
    let u32_at = |i: usize| u32::from_le_bytes(bmp[i..i + 4].try_into().unwrap());
    let offset = u32_at(10) as usize;
    if offset < 118
        || u32_at(14) != 40
        || u32_at(18) != width
        || u32_at(22) != height
        || bmp[26..30] != [1, 0, 4, 0]
        || u32_at(30) != 0
    {
        return Err(invalid(
            "unexpected EvenHub BMP dimensions, format, or depth",
        ));
    }
    let count = pixel_count(width, height)?;
    let stride = (width as usize).div_ceil(2).next_multiple_of(4);
    let rows = bmp
        .get(offset..)
        .filter(|rows| rows.len() >= stride * height as usize)
        .ok_or_else(|| invalid("truncated EvenHub BMP pixel data"))?;
    let mut rgba = Vec::with_capacity(count * 4);
    for row in rows[..stride * height as usize].chunks_exact(stride).rev() {
        for x in 0..width as usize {
            let packed = row[x / 2];
            let index = if x % 2 == 0 { packed >> 4 } else { packed & 15 };
            let gray = bmp[54 + usize::from(index) * 4];
            rgba.extend_from_slice(&[gray, gray, gray, 255]);
        }
    }
    Ok(rgba)
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn scale_local_hub_image(
    input: LocalHubImageInput,
    max_width: u32,
    max_height: u32,
) -> Result<LocalHubRawImage> {
    fit(normalize_local_hub_image(input)?, max_width, max_height)
}

fn fit(image: LocalHubRawImage, max_width: u32, max_height: u32) -> Result<LocalHubRawImage> {
    if max_width == 0 || max_height == 0 {
        return Err(invalid("image limits must be positive"));
    }
    if image.width <= max_width && image.height <= max_height {
        return Ok(image);
    }
    let scale =
        (max_width as f64 / image.width as f64).min(max_height as f64 / image.height as f64);
    let width = ((image.width as f64 * scale) as u32).max(1);
    let height = ((image.height as f64 * scale) as u32).max(1);
    let mut pixels = Vec::with_capacity(pixel_count(width, height)?);
    for y in 0..height {
        let sy = y as u64 * image.height as u64 / height as u64;
        for x in 0..width {
            let sx = x as u64 * image.width as u64 / width as u64;
            pixels.push(image.pixels[(sy * image.width as u64 + sx) as usize]);
        }
    }
    from_argb(width, height, pixels)
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn prepare_local_hub_image(
    input: LocalHubImageInput,
    title: String,
) -> Result<LocalHubPreparedImage> {
    let image = prepare_pixels(input, MAX_IMAGE_INPUT)?;
    preview(&image, title)
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn prepare_local_hub_sample_image() -> Result<LocalHubPreparedImage> {
    let (width, height) = image::Grid::PAGE.lens;
    prepare_local_hub_image(
        LocalHubImageInput::Argb {
            width,
            height,
            pixels: image::sample_pixels(width, height).map_err(invalid)?,
        },
        "Test image".into(),
    )
}

fn prepare_pixels(input: LocalHubImageInput, input_limit: usize) -> Result<LocalHubRawImage> {
    let input_bytes = match &input {
        LocalHubImageInput::Argb { pixels, .. } => pixels.len().saturating_mul(4),
        LocalHubImageInput::Rgba { bytes, .. }
        | LocalHubImageInput::Png { bytes }
        | LocalHubImageInput::Bmp { bytes, .. } => bytes.len(),
        LocalHubImageInput::Tile { tile } => tile.bmp.len(),
    };
    if input_bytes > input_limit {
        return Err(invalid(format!(
            "image input {input_bytes}B exceeds limit {input_limit}B"
        )));
    }
    let (width, height) = image::Grid::PAGE.lens;
    fit(normalize_local_hub_image(input)?, width, height)
}

/// Render the image using the lens's four-bit grayscale levels.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn local_hub_grayscale_preview(input: LocalHubImageInput) -> Result<Vec<u8>> {
    grayscale_preview(&normalize_local_hub_image(input)?)
}

fn grayscale_preview(image: &LocalHubRawImage) -> Result<Vec<u8>> {
    let levels: Vec<_> = image
        .pixels
        .iter()
        .map(|pixel| {
            let [a, r, g, b] = pixel.to_be_bytes();
            if a == 0 {
                0
            } else {
                ((0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)).round() as u8
                    >> 4)
                    * 17
            }
        })
        .collect();
    encode(image.width, image.height, ColorType::Grayscale, &levels)
}

fn preview(image: &LocalHubRawImage, title: String) -> Result<LocalHubPreparedImage> {
    let (width, height) = (image.width, image.height);
    let preview_png = grayscale_preview(image)?;
    let preview_data_uri = format!("data:image/png;base64,{}", STANDARD.encode(&preview_png));
    let tiles = g2_page_tiles(image.pixels.clone(), width, height)?;
    let title = title.trim();
    let title = sanitize_local_hub_text(
        if title.is_empty() {
            "Image".into()
        } else {
            title.into()
        },
        120,
    );
    Ok(LocalHubPreparedImage {
        title,
        width,
        height,
        preview_png,
        preview_data_uri,
        tiles,
    })
}

#[cfg_attr(feature = "uniffi", uniffi::export)]
impl CompanionSession {
    /// Prepare a gallery image and queue it through the ordinary EvenHub transfer.
    pub fn show_local_hub_image(
        &self,
        input: LocalHubImageInput,
        title: String,
    ) -> Result<LocalHubPreparedImage> {
        self.show_local_hub_image_with_limit(input, title, MAX_IMAGE_INPUT as u32)
    }

    /// Apply a host-supplied gallery input limit before decoding or writing.
    pub fn show_local_hub_image_with_limit(
        &self,
        input: LocalHubImageInput,
        title: String,
        max_image_bytes: u32,
    ) -> Result<LocalHubPreparedImage> {
        let image = prepare_pixels(input, max_image_bytes.max(1024) as usize)?;
        let prepared = preview(&image, title)?;
        let mut state = self.inner.lock().unwrap();
        state.ensure_open()?;
        state.hub_action("show-bitmap", &json!({
            "title": prepared.title, "width": image.width, "height": image.height, "argb": image.pixels,
        }))?;
        Ok(prepared)
    }
}
