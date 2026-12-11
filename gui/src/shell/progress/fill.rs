//! The Dock icon while downloading: the app icon dimmed to grey, with the
//! colored icon showing from the bottom up to the fraction done.
use image::{imageops, ImageEncoder, RgbaImage};

/// Brightness of the grey part.
const DIM: f32 = 0.45;

pub struct Fill {
    color: RgbaImage,
    dim: RgbaImage,
    /// First row of the opaque tile, and the row after its last: the icon
    /// has a transparent margin, and the fill follows the tile.
    top: u32,
    bottom: u32,
}

impl Fill {
    /// Decode the icon and scale it to `px` square (None if it can't be
    /// decoded or is blank).
    pub fn new(png: &[u8], px: u32) -> Option<Self> {
        let mut src = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.into_rgba8();
        // Scale premultiplied, or the clear margin's color bleeds into the edge.
        for p in src.pixels_mut() {
            let a = u16::from(p[3]);
            for c in &mut p.0[..3] {
                *c = ((u16::from(*c) * a + 127) / 255) as u8;
            }
        }
        let mut color = imageops::resize(&src, px, px, imageops::FilterType::CatmullRom);
        for p in color.pixels_mut() {
            let a = u16::from(p[3]);
            for c in &mut p.0[..3] {
                *c = (u16::from(*c) * 255 + a / 2).checked_div(a).map_or(0, |v| v.min(255) as u8);
            }
        }
        let mut dim = color.clone();
        for p in dim.pixels_mut() {
            let [r, g, b, a] = p.0;
            let l = (0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b)) * DIM;
            let l = l.round().clamp(0.0, 255.0) as u8;
            p.0 = [l, l, l, a];
        }
        let opaque = |y: u32| (0..px).any(|x| color.get_pixel(x, y)[3] > 0);
        let top = (0..px).find(|&y| opaque(y))?;
        let bottom = (0..px).rev().find(|&y| opaque(y))? + 1;
        Some(Self { color, dim, top, bottom })
    }

    /// The bottom `percent` of the tile in color, the rest grey.
    pub fn compose(&self, percent: u8) -> RgbaImage {
        let rows = self.bottom - self.top;
        let colored = (rows * u32::from(percent.min(100)) + 50) / 100;
        let cut = (self.bottom - colored) as usize * self.color.width() as usize * 4;
        let mut out = self.dim.clone();
        let raw: &mut [u8] = &mut out;
        raw[cut..].copy_from_slice(&self.color.as_raw()[cut..]);
        out
    }

    /// `compose` as a PNG file.
    pub fn png(&self, percent: u8) -> Option<Vec<u8>> {
        let img = self.compose(percent);
        let mut buf = Vec::new();
        image::codecs::png::PngEncoder::new(&mut buf).write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8).ok()?;
        Some(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill() -> Fill {
        Fill::new(include_bytes!("../../../../packaging/icon-1024.png"), 64).expect("icon decodes")
    }

    fn grey(p: &image::Rgba<u8>) -> bool {
        p[0] == p[1] && p[1] == p[2]
    }

    #[test]
    fn fills_the_tile_from_the_bottom() {
        let f = fill();
        // the icon's transparent margin is outside the tile
        assert!(f.top > 0 && f.bottom < 64 && f.bottom - f.top > 48, "{}..{}", f.top, f.bottom);
        let x = 32;
        // just inside the tile's bottom and top edges (the middle column
        // crosses the orange tile, not a white disc, at these rows)
        let (low, high) = (f.bottom - 2, f.top + 2);
        let none = f.compose(0);
        assert!(grey(none.get_pixel(x, low)) && grey(none.get_pixel(x, high)));
        // grey and darker than the colored icon
        let c = f.color.get_pixel(x, low);
        assert!(!grey(c) && c[0] > none.get_pixel(x, low)[0], "{c:?}");
        let half = f.compose(50);
        assert_eq!(half.get_pixel(x, low), c, "the bottom half is in color");
        assert!(grey(half.get_pixel(x, high)), "the top half is grey");
        assert_eq!(f.compose(100), f.color);
        assert_eq!(f.compose(200), f.color, "clamped");
        // alpha is kept: the corners stay clear
        assert_eq!(none.get_pixel(0, 0)[3], 0);
    }

    #[test]
    fn png_round_trips() {
        let f = fill();
        let png = f.png(42).expect("encodes");
        let back = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap().into_rgba8();
        assert_eq!(back, f.compose(42));
        assert!(Fill::new(b"not a png", 64).is_none());
    }
}
