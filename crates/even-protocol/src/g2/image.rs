//! G2 EvenHub 4-bit BMP tiles for the 576×288 lens or a page with navigation.
use crate::errors::{EmulatorError, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageTile {
    pub id: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub bmp: Vec<u8>,
}

fn bmp(width: usize, height: usize, pixel: impl Fn(usize, usize) -> u8) -> Vec<u8> {
    let row_bytes = width.div_ceil(2);
    let stride = (row_bytes + 3) & !3;
    let image_size = stride * height;
    let offset = 14 + 40 + 64;
    let mut data = vec![0u8; offset + image_size];
    data[0..2].copy_from_slice(b"BM");
    let file_len = data.len() as u32;
    data[2..6].copy_from_slice(&file_len.to_le_bytes());
    data[10..14].copy_from_slice(&(offset as u32).to_le_bytes());
    data[14..18].copy_from_slice(&40u32.to_le_bytes());
    data[18..22].copy_from_slice(&(width as u32).to_le_bytes());
    data[22..26].copy_from_slice(&(height as u32).to_le_bytes());
    data[26..28].copy_from_slice(&1u16.to_le_bytes());
    data[28..30].copy_from_slice(&4u16.to_le_bytes());
    data[34..38].copy_from_slice(&(image_size as u32).to_le_bytes());
    data[46..50].copy_from_slice(&16u32.to_le_bytes());
    for i in 0..16 {
        data[54 + i * 4..54 + i * 4 + 3].fill((i * 17) as u8);
    }
    for row in 0..height {
        let y = height - 1 - row;
        for x in (0..width).step_by(2) {
            let high = pixel(x, y) & 0x0f;
            let low = if x + 1 < width {
                pixel(x + 1, y) & 0x0f
            } else {
                0
            };
            data[offset + row * stride + x / 2] = high << 4 | low;
        }
    }
    data
}

fn luma(argb: u32) -> u8 {
    if argb >> 24 == 0 {
        return 0;
    }
    let red = ((argb >> 16) & 255) as f64;
    let green = ((argb >> 8) & 255) as f64;
    let blue = (argb & 255) as f64;
    ((0.299 * red + 0.587 * green + 0.114 * blue).round() as u8 >> 4).min(15)
}

/// Physical G2 dimensions. The page layout reserves the top 32 rows for navigation.
#[derive(Debug, Clone, Copy)]
pub struct Grid {
    pub lens: (u32, u32),
    pub tile: (u32, u32),
    pub origin: (u32, u32),
    pub columns: i32,
    pub rows: i32,
}
impl Grid {
    pub const LENS: Self = Self {
        lens: (576, 288),
        tile: (288, 144),
        origin: (0, 0),
        columns: 2,
        rows: 2,
    };
    pub const PAGE: Self = Self {
        lens: (576, 256),
        tile: (288, 128),
        origin: (0, 32),
        columns: 2,
        rows: 2,
    };
    pub fn render(self, argb: &[u32], width: u32, height: u32) -> Result<Vec<ImageTile>> {
        if width == 0 || height == 0 || self.lens.0 == 0 || self.lens.1 == 0 {
            return Err(EmulatorError::protocol("invalid source size"));
        }
        if u64::from(width) * u64::from(height) > argb.len() as u64 {
            return Err(EmulatorError::protocol("pixel buffer too small"));
        }
        let (w, h) = self.tile;
        if !(20..=288).contains(&w) || !(20..=144).contains(&h) {
            return Err(EmulatorError::protocol(format!(
                "tile size out of G2 limits: {w}x{h}"
            )));
        }
        let count = i64::from(self.rows) * i64::from(self.columns);
        if self.rows < 0 || self.columns < 0 || count > 15 * 29 {
            return Err(EmulatorError::protocol(format!(
                "Illegal Capacity: {count}"
            )));
        }
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut tiles = Vec::with_capacity(count as usize);
        for ty in 0..self.rows as u32 {
            for tx in 0..self.columns as u32 {
                let scale = |delta: u32, src: u32, dst: u32| {
                    ((u64::from(delta) * u64::from(src) / u64::from(dst)) as usize)
                        .min(src as usize - 1)
                };
                let image = build_bmp(w, h, |x, y| {
                    let sx = scale(tx * w + x, width, self.lens.0);
                    let sy = scale(ty * h + y, height, self.lens.1);
                    luma(argb[sy * width as usize + sx])
                })?;
                tiles.push(ImageTile {
                    id: format!("t{tx}-{ty}"),
                    x: self.origin.0.saturating_add(tx * w),
                    y: self.origin.1.saturating_add(ty * h),
                    width: w,
                    height: h,
                    bmp: image,
                });
            }
        }
        Ok(tiles)
    }
}

pub fn page_tiles(argb: &[u32], width: u32, height: u32) -> Result<Vec<ImageTile>> {
    Grid::PAGE.render(argb, width, height)
}

pub fn build_bmp(width: u32, height: u32, pixel: impl Fn(u32, u32) -> u8) -> Result<Vec<u8>> {
    if width == 0 || height == 0 || width > 576 || height > 288 {
        return Err(EmulatorError::protocol(format!(
            "invalid image size {width}x{height}"
        )));
    }
    Ok(bmp(width as usize, height as usize, |x, y| {
        pixel(x as u32, y as u32)
    }))
}

pub fn sample_pixels(width: u32, height: u32) -> Result<Vec<u32>> {
    if width > 576 || height > 288 || width == 0 || height == 0 {
        return Err(EmulatorError::protocol("invalid G2 sample size"));
    }
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            let border = x < 6 || y < 6 || x + 6 >= width || y + 6 >= height;
            let cross = x.abs_diff(width / 2) < 4 || y.abs_diff(height / 2) < 4;
            let v = if border || cross {
                255
            } else if (x / 24 + y / 24).is_multiple_of(2) {
                24
            } else {
                0
            };
            pixels.push(0xff000000 | (v * 0x010101));
        }
    }
    Ok(pixels)
}

#[derive(Debug, PartialEq, Eq)]
pub struct Fragment<'a> {
    pub tile_id: &'a str,
    pub index: usize,
    pub offset: usize,
    pub data: &'a [u8],
    pub is_last: bool,
}
pub const SAFE_FRAGMENT_SIZE: usize = 4096;
pub fn fragments<'a>(tile_id: &'a str, bytes: &'a [u8], size: usize) -> Result<Vec<Fragment<'a>>> {
    if size == 0 {
        return Err(EmulatorError::protocol("maxSize must be > 0"));
    }
    let count = bytes.len().div_ceil(size).max(1);
    Ok((0..count)
        .map(|index| {
            let offset = index * size;
            Fragment {
                tile_id,
                index,
                offset,
                data: &bytes[offset..offset.saturating_add(size).min(bytes.len())],
                is_last: index + 1 == count,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn page_tiles_preserve_palette_rows_and_coordinates() {
        let tiles = page_tiles(&[0xff000000, 0xffffffff], 2, 1).unwrap();
        assert_eq!(tiles.len(), 4);
        assert_eq!((tiles[3].x, tiles[3].y), (288, 160));
        assert_eq!(&tiles[0].bmp[..2], b"BM");
        assert_eq!(tiles[0].bmp.len(), 118 + 144 * 128);
        assert_eq!(&tiles[0].bmp[118..122], &[0, 0, 0, 0]);
        assert_eq!(&tiles[1].bmp[118..122], &[255, 255, 255, 255]);
        assert_eq!(&tiles[1].bmp[114..118], &[255, 255, 255, 0]);
    }
    #[test]
    fn source_typescript_page_tiles_golden_vectors() {
        use sha2::{Digest, Sha256};
        let tiles = page_tiles(
            &[
                0xffff0000, 0xff00ff00, 0xff0000ff, 0xffffffff, 0xff000000, 0x00ffffff,
            ],
            3,
            2,
        )
        .unwrap();
        let expected = [
            "1953edfafe288a8ddb50dc874511357acdf25923c89ddc3d644429f3ce0a1967",
            "e871f9128b129dc9984ce02df2a89b58a2373a40b4a1bcc8832b756e34db9ae9",
            "17217100f1e5ea1b4dff2d097cefe126576bc36af68024cb99bcc410db3b0e52",
            "b24c7d8f4976f5c4891baf147587262871663773c734350deca36751d520397a",
        ];
        for (tile, expected_hash) in tiles.iter().zip(expected) {
            assert_eq!(
                crate::util::bytes_to_hex(&Sha256::digest(&tile.bmp)),
                expected_hash
            );
        }
    }
    #[test]
    fn rejects_incomplete_pixels() {
        assert!(page_tiles(&[0], 2, 1).is_err());
    }
}
