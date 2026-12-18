use super::layout::{Block, COLUMN_GAP, LABEL, Layout, PAD, POOL_GAP, POOL_LABEL_X, ROW, TITLE, VALUE, gb, pool_rows};
use super::{FrameGeneration, Lows, Vram, graph};
use crate::text::{Face, TextStyle, baseline, fit, measure};
use crate::{Canvas, Picture, Point, Rect, Rgb, Theme, widgets};

impl Layout<'_> {
    pub fn draw(self, t: &Theme, scale: f32) -> Picture {
        let mut canvas = Canvas::new(self.size, scale, t.bg);
        for (r, block) in self.blocks {
            let y = r.center().y;
            match block {
                Block::Header(version) => {
                    widgets::logo(&mut canvas, t, Point::new(r.x, r.y), ROW);
                    let brand = TextStyle::new(Face::ItalicBlack, 15.0);
                    let end = left(&mut canvas, r.x + ROW + 7.0, y, "VODKA", brand, t.fg);
                    let version = fit(version, VALUE, r.right() - end - 10.0);
                    right(&mut canvas, r.right(), y, &version, VALUE, t.muted);
                }
                Block::Rate(fps, ms) => rate(&mut canvas, t, r, fps, ms),
                Block::Resolution(render, low) => resolution(&mut canvas, t, r, render, low),
                Block::Graph(frames) => graph::draw(&mut canvas, t, r, frames),
                Block::Lows(lows) => trio(&mut canvas, t, r, lows),
                Block::Generation(fg) => generation(&mut canvas, t, r, fg),
                Block::Limiter { heading, tip, urgent } => {
                    canvas.fill(r, t.surface);
                    let mut middle = r.y + 9.0 + ROW / 2.0;
                    for line in heading {
                        left(&mut canvas, PAD, middle, &line, TITLE, if urgent { t.warn } else { t.fg });
                        middle += ROW;
                    }
                    for line in tip {
                        left(&mut canvas, PAD, middle, &line, LABEL, t.muted);
                        middle += ROW;
                    }
                }
                Block::Meter { label, value, fraction, warn } => {
                    let bar = Rect::new(r.x + 106.0, y - 2.5, r.width - 106.0 - 72.0, 5.0);
                    if let Some(f) = fraction.filter(|f| f.is_finite()) {
                        widgets::meter(&mut canvas, t, bar, f.clamp(0.0, 1.0), false);
                    }
                    left(&mut canvas, r.x, y, label, LABEL, t.muted);
                    let colour = if warn { t.warn } else { t.fg };
                    right(&mut canvas, r.right(), y, &fit(&value, VALUE, 62.0), VALUE, colour);
                }
                Block::Line { label, value, warn } => {
                    let end = left(&mut canvas, r.x, y, label, LABEL, t.muted);
                    let width = if label.is_empty() { r.width } else { r.right() - end - 10.0 };
                    let colour = if warn { t.warn } else { t.fg };
                    right(&mut canvas, r.right(), y, &fit(&value, VALUE, width), VALUE, colour);
                }
                Block::Memory(vram) => memory(&mut canvas, t, r, vram),
                Block::Divider => canvas.fill(r, t.line),
            }
        }
        canvas.outline(Rect::new(0.0, 0.0, self.size.width, self.size.height), 10.0, 1.0, t.line);
        canvas.finish(10.0)
    }
}

pub(super) fn left(c: &mut Canvas, x: f32, y: f32, text: &str, style: TextStyle, colour: Rgb) -> f32 {
    x + c.text(Point::new(x, baseline(y, style)), text, style, colour)
}

pub(super) fn right(c: &mut Canvas, x: f32, y: f32, text: &str, style: TextStyle, colour: Rgb) -> f32 {
    let start = x - measure(text, style);
    left(c, start, y, text, style, colour);
    start
}

fn rate(c: &mut Canvas, t: &Theme, r: Rect, fps: Option<f32>, ms: Option<f32>) {
    let y = r.bottom() - 10.0;
    let mut end = r.right();
    if let Some(ms) = ms {
        let style = TextStyle::new(Face::Bold, 17.0);
        let value = fit(&format!("{ms:.1} ms"), style, r.width * 0.4);
        end = right(c, end, y, &value, style, t.fg) - 10.0;
    }
    if let Some(fps) = fps {
        let units = TextStyle::new(Face::ItalicBold, 16.0);
        let digits = format!("{:.0}", fps.clamp(0.0, 9999.0));
        let mut style = TextStyle::new(Face::ItalicBlack, 50.0);
        let available = end - r.x - measure("FPS", units) - 7.0;
        style.size *= (available / measure(&digits, style)).min(1.0);
        let after = left(c, r.x, r.center().y, &digits, style, t.fg);
        left(c, after.max(r.x + 64.0) + 7.0, y, "FPS", units, t.muted);
    }
}

fn low(ms: f32) -> String {
    if ms.is_finite() && ms > 0.0 {
        format!("{:.0}", (1000.0 / ms).min(9999.0))
    } else {
        "-".to_owned()
    }
}

fn resolution(c: &mut Canvas, t: &Theme, r: Rect, render: Option<([u32; 2], [u32; 2])>, lows: Option<Lows>) {
    let y = r.center().y;
    let mut end = r.right();
    if let Some(lows) = lows {
        let x = right(c, end, y, &low(lows.one_percent_ms), VALUE, t.fg);
        end = right(c, x, y, "1% low ", LABEL, t.muted) - 10.0;
    }
    if let Some(([w, h], [ow, oh])) = render {
        let from = fit(&format!("{w}×{h}"), VALUE, (end - r.x) * 0.5);
        let x = left(c, r.x, y, &from, VALUE, t.fg);
        left(c, x, y, &fit(&format!(" to {ow}×{oh}"), LABEL, end - x), LABEL, t.muted);
    }
}

fn trio(c: &mut Canvas, t: &Theme, r: Rect, lows: Lows) {
    let labels = ["1% low", "0.1% low", "Longest, last minute"];
    let figures = [low(lows.one_percent_ms), low(lows.tenth_percent_ms), format!("{:.1} ms", lows.longest_ms)];
    let widths = labels.map(|s| measure(s, LABEL));
    let gap = (r.width - widths.iter().sum::<f32>()) / 2.0;
    let style = TextStyle::new(Face::Bold, 16.0);
    let mut x = r.x;
    for ((label, value), width) in labels.into_iter().zip(figures).zip(widths) {
        left(c, x, r.y + ROW / 2.0, label, LABEL, t.muted);
        let value = fit(&value, style, (r.right() - x).min(width + gap - 4.0));
        left(c, x, r.bottom() - ROW / 2.0, &value, style, t.fg);
        x += width + gap;
    }
}

fn generation(c: &mut Canvas, t: &Theme, r: Rect, fg: &FrameGeneration) {
    let y = r.center().y;
    let value = fit(&format!("{:.0} FPS", fg.fps), VALUE, 78.0);
    let end = right(c, r.right(), y, &value, VALUE, t.fg) - 8.0;
    let suffix = format!(" frame generation {:.1}x (est.)", fg.ratio);
    let width = end - r.x;
    let remaining = width - measure(&suffix, LABEL);
    let label = if !fg.backend.is_empty() && remaining >= measure("DLSS", LABEL) {
        format!("{}{suffix}", fit(&fg.backend, LABEL, remaining))
    } else {
        format!("Frame generation {:.1}x (est.)", fg.ratio)
    };
    left(c, r.x, y, &fit(&label, LABEL, width), LABEL, t.muted);
}

fn memory(c: &mut Canvas, t: &Theme, r: Rect, vram: &Vram) {
    let y = r.y + ROW / 2.0;
    left(c, r.x, y, "VRAM", LABEL, t.muted);
    let target = vram.target.filter(|&n| n > 0).unwrap_or(vram.budget);
    let of = if target > 0 { format!(" of {:.1} GB", gb(target)) } else { " GB".into() };
    let end = right(c, r.right(), y, &of, LABEL, t.muted);
    let colour = if target > 0 && vram.used > target { t.warn } else { t.fg };
    right(c, end, y, &format!("{:.1}", gb(vram.used)), VALUE, colour);

    let bar = Rect::new(r.x, r.y + ROW + 6.0, r.width, 8.0);
    widgets::vram_bar(c, t, bar, vram);
    let mut index = 0;
    let mut y = bar.bottom() + 8.0 + ROW / 2.0;
    for row in pool_rows(&vram.pools, r.width) {
        let column = if row.len() == 1 { r.width } else { (r.width - COLUMN_GAP) / 2.0 };
        let mut x = r.x;
        for pool in row {
            let colour = widgets::segment_colour(t, index, vram.pools.len());
            c.rounded(Rect::new(x, y - 4.0, 8.0, 8.0), 2.0, colour);
            let amount = fit(&format!("{:.1}", gb(pool.bytes)), VALUE, column * 0.5);
            let end = right(c, x + column, y, &amount, VALUE, t.fg);
            let label = fit(&pool.name, LABEL, end - x - POOL_LABEL_X - POOL_GAP);
            left(c, x + POOL_LABEL_X, y, &label, LABEL, t.muted);
            index += 1;
            x += column + COLUMN_GAP;
        }
        y += ROW + 1.0;
    }
}
