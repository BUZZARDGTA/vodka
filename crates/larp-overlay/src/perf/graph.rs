use super::PerfView;
use super::draw::{left, low, right};
use super::layout::{CAPTION, LABEL, PAD, ROW, VALUE};
use crate::text::{Face, TextStyle, fit, measure};
use crate::{Canvas, Point, Rect, Theme};

const STYLE: TextStyle = TextStyle::new(Face::SemiBold, 12.0);
const AXIS: f32 = 40.0;

struct Hitch {
    point: Point,
    label: String,
    rect: Rect,
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y
}

fn peaks(samples: &[f32]) -> Vec<usize> {
    let mut order: Vec<_> = (0..samples.len()).collect();
    order.sort_unstable_by(|&a, &b| samples[b].total_cmp(&samples[a]));
    let Some(&middle) = order.get(order.len() / 2) else { return order };
    let median = samples[middle] / 2.0 + samples[order[(order.len() - 1) / 2]] / 2.0;
    let threshold = 30.0_f32.max(1.5 * median);
    order.retain(|&i| samples[i] > threshold);
    order
}

fn hitches(plot: Rect, samples: &[f32], points: &[Point], peaks: &[usize]) -> Vec<Hitch> {
    let mut chosen: Vec<Hitch> = Vec::new();
    for &i in peaks {
        let point = points[i];
        let label = fit(&format!("{:.1} ms", samples[i]), STYLE, 90.0);
        let width = measure(&label, STYLE);
        let y = (point.y + 1.0).clamp(plot.y + 8.0, plot.bottom() - 20.0);
        let mut xs = [point.x + 8.0, point.x - 8.0 - width];
        if point.x > plot.right() - 70.0 {
            xs.reverse();
        }
        for x in xs {
            let rect = Rect::new(x - 2.0, y - 7.0, width + 4.0, 14.0);
            if rect.x < plot.x || rect.right() > plot.right() {
                continue;
            }
            // Reserve the peak as well as its label, even when two labels
            // could be made to face away from one another.
            if chosen.iter().any(|h| {
                (point.x - h.point.x).abs() < width.max(h.rect.width) + 8.0 || overlaps(rect, h.rect)
            }) {
                continue;
            }
            chosen.push(Hitch { point, label, rect });
            break;
        }
    }
    chosen
}

fn caption(c: &mut Canvas, t: &Theme, r: Rect, view: &PerfView) {
    let y = r.y + CAPTION - ROW / 2.0;
    let label = if view.frame_generation.is_some() { "Real frame time" } else { "Frame time" };
    let start = left(c, r.x + PAD, y, label, LABEL, t.muted);
    let mut end = r.right() - PAD;
    if view.full.is_none() {
        if let Some(lows) = view.lows {
            let x = right(c, end, y, &low(lows.one_percent_ms), VALUE, t.fg);
            end = right(c, x, y, "1% low ", LABEL, t.muted) - 10.0;
        }
        if let Some(ms) = view.frame_ms {
            left(c, start, y, &fit(&format!(" {ms:.1} ms"), VALUE, end - start), VALUE, t.fg);
        }
    } else if let Some(ms) = view.frame_ms {
        right(c, end, y, &fit(&format!("{ms:.1} ms"), VALUE, end - start - 10.0), VALUE, t.fg);
    }
}

pub(super) fn draw(c: &mut Canvas, t: &Theme, r: Rect, view: &PerfView) {
    c.fill(r, t.panel);
    caption(c, t, r, view);
    let axis = if view.full.is_some() { AXIS } else { 0.0 };
    let plot = Rect::new(r.x + axis, r.y + CAPTION, r.width - axis, r.height - CAPTION);
    let frames = &view.frames_ms;
    let samples: Vec<_> = frames[frames.len().saturating_sub(120)..].iter().copied()
        .filter(|v| v.is_finite() && *v >= 0.0).collect();
    let longest = samples.iter().copied().fold(0.0, f32::max);
    let top = (f64::from(longest) * 1.1).max(46.0);
    let y = |v: f32| plot.bottom() - (f64::from(v) / top) as f32 * plot.height;
    if view.full.is_some() {
        let mut previous = plot.bottom() - 11.0;
        right(c, plot.x - 6.0, previous, "ms", STYLE, t.muted);
        for (time, label) in [(16.7, "17"), (33.3, "33")] {
            let y = y(time);
            if previous - y >= 14.0 {
                right(c, plot.x - 6.0, y, label, STYLE, t.muted);
                previous = y;
            }
            let mut x = plot.x;
            while x < plot.right() {
                c.fill(Rect::new(x, y - 0.5, 2.0, 1.0), t.line_strong);
                x += 6.0;
            }
        }

        if !samples.is_empty() && previous == plot.bottom() - 11.0 {
            let label = fit(&format!("{longest:.0}"), STYLE, AXIS - 9.0);
            right(c, plot.x - 6.0, y(longest), &label, STYLE, t.muted);
        }
    }
    if samples.is_empty() {
        return;
    }
    let points: Vec<_> = samples.iter().enumerate().map(|(i, &v)| {
        let x = if samples.len() == 1 {
            plot.right() - 4.0
        } else {
            plot.x + i as f32 / (samples.len() - 1) as f32 * plot.width
        };
        Point::new(x, y(v))
    }).collect();
    c.clipped(plot, |c| {
        if points.len() == 1 {
            c.circle(points[0], 2.5, t.accent);
        } else {
            let mut fill = points.clone();
            fill.push(Point::new(plot.right(), plot.bottom()));
            fill.push(Point::new(plot.x, plot.bottom()));
            c.polygon(&fill, t.panel.mix(t.accent, 0.2));
            c.line(&points, 1.8, t.accent);
        }
        let peaks = peaks(&samples);
        for &i in &peaks {
            c.circle(points[i], 4.35, t.panel);
            c.circle(points[i], 2.85, t.fg);
        }
        for h in hitches(plot, &samples, &points, &peaks) {
            c.fill(h.rect, t.panel);
            left(c, h.rect.x + 2.0, h.rect.center().y, &h.label, STYLE, t.fg);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_larger_hitch_first_and_stays_inside_plot() {
        for plot in [Rect::new(AXIS, 0.0, 276.0, 80.0), Rect::new(0.0, 25.0, 280.0, 38.0)] {
            check_labels(plot);
        }
    }

    fn check_labels(plot: Rect) {
        let mut samples = [16.0; 120];
        samples[0] = 42.0;
        samples[1] = 41.7;
        samples[60] = 30.0;
        samples[119] = 500.0;
        let points: Vec<_> = samples.iter().enumerate().map(|(i, &v)| {
            Point::new(plot.x + i as f32 * plot.width / 119.0, plot.bottom() - v / 550.0 * plot.height)
        }).collect();
        let labels = hitches(plot, &samples, &points, &peaks(&samples));
        assert_eq!(labels.iter().map(|h| h.label.as_str()).collect::<Vec<_>>(), ["500.0 ms", "42.0 ms"]);
        for h in labels {
            assert!(h.rect.x >= plot.x && h.rect.right() <= plot.right());
            assert!(h.rect.y >= plot.y && h.rect.bottom() <= plot.bottom());
        }
        samples.fill(28.0);
        samples[1] = 42.0;
        assert!(peaks(&samples).is_empty());
    }
}
