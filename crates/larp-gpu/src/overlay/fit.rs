//! Positions are in output pixels. Scale and the notice's wrapping width
//! go to the same layout that measured the picture.

use larp_overlay::{Notice, Point, Size, settings::SIZE};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fit {
    pub x: u32,
    pub y: u32,
    pub scale: f32,
    pub most: f32,
}

impl Fit {
    pub fn point(self, (width, height): (u32, u32), [x, y]: [f32; 2]) -> Point {
        Point::new(
            (x * width as f32 - self.x as f32) / self.scale,
            (y * height as f32 - self.y as f32) / self.scale,
        )
    }
}

pub(super) fn settings((width, height): (u32, u32)) -> Option<Fit> {
    if width == 0 || height == 0 {
        return None;
    }
    let scale = (width as f32 / 1280.0).min(height as f32 / 720.0);
    let x = (width - (SIZE.width * scale).round() as u32) / 2;
    let y = (height - (SIZE.height * scale).round() as u32) / 2;
    Some(Fit { x, y, scale, most: SIZE.width })
}

pub(super) fn corner((width, height): (u32, u32), size: Size, percent: u32) -> Option<Fit> {
    let unit = height as f32 / 720.0;
    let inset = (14.0 * unit).round() as u32;
    let requested = (0.82 * unit * percent as f32 / 100.0).max(11.0 / 13.5);
    let scale = requested
        .min(width.checked_sub(2 * inset)? as f32 / size.width)
        .min(height.checked_sub(2 * inset)? as f32 / size.height);
    (scale >= 0.5).then_some(Fit { x: inset, y: inset, scale, most: size.width })
}

/// Edges of the panels already recorded in this present.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Room {
    pub corner_right: u32,
    pub corner_bottom: u32,
    pub top_bottom: u32,
}

pub(super) fn notice((width, height): (u32, u32), room: Room, view: &Notice) -> Option<Fit> {
    let unit = height as f32 / 720.0;
    let pad = (16.0 * unit).round().max(1.0) as u32;
    let top = pad.max(room.top_bottom + pad / 2);
    let right = width.checked_sub(pad)?;
    let bottom = height.checked_sub(pad / 2)?;
    let beside = if top < room.corner_bottom { room.corner_right + pad } else { pad };
    let under = top.max(room.corner_bottom + pad / 2);

    // Try wrapping beside F9 before going under it. A very narrow sliver
    // cannot hold the warning icon, text and key hints together.
    for (left, y) in [(beside, top), (pad, under)] {
        if left >= right || y >= bottom {
            continue;
        }
        let available = (right - left) as f32;
        let mut scale = (0.82 * unit).max(11.0 / 13.5).min(available / 320.0);
        while scale >= 0.5 {
            let most = available / scale;
            let size = view.size(most);
            let w = (size.width * scale).round() as u32;
            let h = (size.height * scale).round() as u32;
            if w <= right - left && h <= bottom - y {
                let x = ((width - w) / 2).clamp(left, right - w);
                return Some(Fit { x, y, scale, most });
            }
            if scale == 0.5 {
                break;
            }
            let limit = (available / size.width).min((bottom - y) as f32 / size.height);
            scale = limit.min(scale - 0.001).max(0.5);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_point_inverts_the_rounded_origin_after_client_stretch() {
        for (output, client) in [
            ((1280, 720), (853, 480)), ((1901, 1067), (1920, 1200)),
            ((3440, 1440), (1700, 700)), ((900, 1500), (900, 1500)),
        ] {
            let panel = settings(output).unwrap();
            let w = (SIZE.width * panel.scale).round() as u32;
            let h = (SIZE.height * panel.scale).round() as u32;
            assert!(w + 2 * panel.x <= output.0 && w + 2 * panel.x + 1 >= output.0);
            assert!(h + 2 * panel.y <= output.1 && h + 2 * panel.y + 1 >= output.1);
            for (x, y) in [(0.0, 0.0), (593.75, 333.5), (1059.0, 639.0), (-12.5, 650.0)] {
                let cx = (panel.x as f32 + x * panel.scale) * client.0 as f32 / output.0 as f32;
                let cy = (panel.y as f32 + y * panel.scale) * client.1 as f32 / output.1 as f32;
                let at = panel.point(output, [cx / client.0 as f32, cy / client.1 as f32]);
                assert!((at.x - x).abs() < 0.001 && (at.y - y).abs() < 0.001, "{at:?}");
            }
        }
        assert_eq!(settings((3440, 1440)).unwrap().scale, 2.0);
        assert!(settings((0, 720)).is_none());
    }

    #[test]
    fn f9_respects_fractional_scale_and_shrinks_on_both_axes() {
        let compact = Size::new(280.0, 119.0);
        let output = (1920, 1080);
        for percent in [75, 100, 125, 150, 200] {
            let fit = corner(output, compact, percent).unwrap();
            assert_eq!((fit.x, fit.y), (21, 21));
            assert!((fit.scale - 1.23 * percent as f32 / 100.0).abs() < 0.001);
        }
        assert!(corner((1280, 720), compact, 75).unwrap().scale * 13.5 >= 11.0);
        let full = Size::new(316.0, 660.0);
        for output in [(1280, 720), (320, 720), (1920, 1080), (3840, 2160)] {
            let fit = corner(output, full, 200).unwrap();
            assert!((full.width * fit.scale).round() as u32 + 2 * fit.x <= output.0);
            assert!((full.height * fit.scale).round() as u32 + 2 * fit.y <= output.1);
        }
        assert!(corner((320, 200), full, 100).is_none());
    }

    #[test]
    fn notices_avoid_f9_and_each_other_beside_then_under() {
        let alert = Notice::Warning {
            headline: "VRAM nearly full".into(),
            detail: "Lower texture quality to leave more room for the game.".into(),
            keys: vec![],
        };
        let progress = Notice::Progress {
            headline: "Preparing shaders".into(), detail: None, done: Some((1, 2)), warning: None,
        };
        for output in [(1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)] {
            for percent in [75, 100, 125, 150, 200] {
                let size = Size::new(316.0, 630.0);
                let f9 = corner(output, size, percent).unwrap();
                let mut room = Room {
                    corner_right: f9.x + (size.width * f9.scale).round() as u32,
                    corner_bottom: f9.y + (size.height * f9.scale).round() as u32,
                    top_bottom: 0,
                };
                for view in [&progress, &alert] {
                    let fit = notice(output, room, view).unwrap();
                    let size = view.size(fit.most);
                    let right = fit.x + (size.width * fit.scale).round() as u32;
                    let bottom = fit.y + (size.height * fit.scale).round() as u32;
                    assert!(right <= output.0 && bottom <= output.1);
                    assert!(fit.x >= room.corner_right && fit.y >= room.top_bottom);
                    room.top_bottom = bottom;
                }
            }
        }
        let room = Room { corner_right: 1170, corner_bottom: 320, top_bottom: 130 };
        assert!(notice((1280, 720), room, &alert).unwrap().y > room.corner_bottom);
        assert!(notice((1280, 720), Room { corner_bottom: 710, ..room }, &alert).is_none());
    }
}
