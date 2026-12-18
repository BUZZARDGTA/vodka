//! Shapes and text drawn into an opaque picture.

use crate::geometry::{Point, Rect, Size};
use crate::text::TextStyle;
use crate::theme::Rgb;

/// How far the launcher's slabs lean: `skewX(-12deg)`.
pub const SLANT: f32 = 0.212_556_56;

/// A panel drawn: `width` x `height` pixels, rows top to bottom.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 3]>,
    /// The radius of the rounded outer corners, in pixels. What lies
    /// outside them is not the panel's: whoever copies the picture leaves
    /// it out ([`Picture::span`]).
    pub corner: u32,
}

impl Picture {
    /// The columns of row `y` that belong to the panel.
    pub fn span(&self, y: u32) -> std::ops::Range<u32> {
        let _ = y;
        todo!("canvas: rounded corners' spans")
    }
}

/// Draws in design units onto pixels `scale` times as fine. Edges are
/// smoothed by how much of a pixel they cover.
pub struct Canvas {
    scale: f32,
    width: u32,
    height: u32,
    pixels: Vec<[u8; 3]>,
    clip: Rect,
}

impl Canvas {
    pub fn new(size: Size, scale: f32, background: Rgb) -> Self {
        let (width, height) = ((size.width * scale).round().max(1.0) as u32, (size.height * scale).round().max(1.0) as u32);
        Self {
            scale,
            width,
            height,
            pixels: vec![background.0; width as usize * height as usize],
            clip: Rect::new(0.0, 0.0, size.width, size.height),
        }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Lays `colour` over a pixel by `cover` (0 to 1), inside the clip.
    pub(crate) fn blend(&mut self, x: i32, y: i32, colour: Rgb, cover: f32) {
        let _ = (x, y, colour, cover);
        todo!("canvas: blend")
    }

    /// Draws with everything outside `clip` left as it is.
    pub fn clipped(&mut self, clip: Rect, draw: impl FnOnce(&mut Self)) {
        let before = self.clip;
        self.clip = before.intersect(clip);
        draw(self);
        self.clip = before;
    }

    pub fn fill(&mut self, rect: Rect, colour: Rgb) {
        self.rounded(rect, 0.0, colour);
    }

    pub fn rounded(&mut self, rect: Rect, radius: f32, colour: Rgb) {
        let _ = (rect, radius, colour);
        todo!("canvas: rounded")
    }

    /// A line `width` thick just inside the rectangle's edge.
    pub fn outline(&mut self, rect: Rect, radius: f32, width: f32, colour: Rgb) {
        let _ = (rect, radius, width, colour);
        todo!("canvas: outline")
    }

    /// The launcher's leaning slab: `rect` skewed by [`SLANT`] about its
    /// middle, its corners rounded, shaded from `top` to `bottom`.
    pub fn slab(&mut self, rect: Rect, radius: f32, top: Rgb, bottom: Rgb) {
        let _ = (rect, radius, top, bottom);
        todo!("canvas: slab")
    }

    pub fn circle(&mut self, center: Point, radius: f32, colour: Rgb) {
        let _ = (center, radius, colour);
        todo!("canvas: circle")
    }

    /// A filled shape, even-odd, its edges smoothed.
    pub fn polygon(&mut self, points: &[Point], colour: Rgb) {
        let _ = (points, colour);
        todo!("canvas: polygon")
    }

    /// A line through `points`, `width` thick, with round joins.
    pub fn line(&mut self, points: &[Point], width: f32, colour: Rgb) {
        let _ = (points, width, colour);
        todo!("canvas: line")
    }

    /// Draws `text` with its baseline's left end at `at`; its width.
    pub fn text(&mut self, at: Point, text: &str, style: TextStyle, colour: Rgb) -> f32 {
        crate::text::draw(self, at, text, style, colour)
    }

    pub fn finish(self, corner: f32) -> Picture {
        Picture {
            corner: (corner * self.scale).round() as u32,
            width: self.width,
            height: self.height,
            pixels: self.pixels,
        }
    }
}
