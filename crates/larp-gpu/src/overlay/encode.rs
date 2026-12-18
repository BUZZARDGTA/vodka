//! Convert the display colours of a picture into the back buffer's format.

use std::mem::MaybeUninit;
use larp_overlay::Picture;
use windows::Win32::Graphics::Dxgi::Common::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Texel {
    Rgba8,
    Bgra8,
    Rgb10a2,
    Rgba16f,
}

impl Texel {
    pub fn for_format(format: DXGI_FORMAT) -> Option<Self> {
        Some(match format {
            DXGI_FORMAT_R8G8B8A8_UNORM => Self::Rgba8,
            DXGI_FORMAT_B8G8R8A8_UNORM => Self::Bgra8,
            DXGI_FORMAT_R10G10B10A2_UNORM => Self::Rgb10a2,
            DXGI_FORMAT_R16G16B16A16_FLOAT => Self::Rgba16f,
            _ => return None,
        })
    }

    pub fn bytes(self) -> usize {
        if self == Self::Rgba16f { 8 } else { 4 }
    }

    pub fn write(self, picture: &Picture, to: &mut [MaybeUninit<u8>], pitch: usize, pq_white: Option<u32>) {
        match self {
            Self::Rgba8 => rows(picture, to, pitch, |[r, g, b]| [r, g, b, 255]),
            Self::Bgra8 => rows(picture, to, pitch, |[r, g, b]| [b, g, r, 255]),
            Self::Rgb10a2 => {
                if let Some(white) = pq_white.map(f32::from_bits) {
                    // Most of the picture is solid fills. Avoid even a hash
                    // lookup for adjacent pixels of the same colour.
                    let mut cache = std::collections::HashMap::new();
                    let mut last = None;
                    rows(picture, to, pitch, |rgb| {
                        if let Some((prev, word)) = last && prev == rgb {
                            return word;
                        }
                        let word = *cache.entry(rgb).or_insert_with(|| crate::hdr::pq_word(rgb, white).to_le_bytes());
                        last = Some((rgb, word));
                        word
                    });
                } else {
                    let ten = |v| u32::from(v) * 1023 / 255;
                    rows(picture, to, pitch, |[r, g, b]| {
                        (ten(r) | ten(g) << 10 | ten(b) << 20 | 3 << 30).to_le_bytes()
                    });
                }
            }
            Self::Rgba16f => {
                let table: [_; 256] = std::array::from_fn(|i| {
                    let c = i as f32 / 255.0;
                    let linear = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
                    half(linear).to_le_bytes()
                });
                rows::<8>(picture, to, pitch, |[r, g, b]| {
                    let [r, g, b, a] = [r, g, b, 255].map(|v| table[v as usize]);
                    [r[0], r[1], g[0], g[1], b[0], b[1], a[0], a[1]]
                });
            }
        }
    }
}

fn rows<const N: usize>(
    picture: &Picture, to: &mut [MaybeUninit<u8>], pitch: usize, mut pixel: impl FnMut([u8; 3]) -> [u8; N],
) {
    let width = picture.width as usize;
    for (row, out) in picture.pixels.chunks_exact(width).zip(to.chunks_exact_mut(pitch)) {
        for (&rgb, dst) in row.iter().zip(out.as_chunks_mut::<N>().0) {
            *dst = pixel(rgb).map(MaybeUninit::new);
        }
    }
}

/// A linear value in [0, 1] as an IEEE half (normal values and zero only).
fn half(v: f32) -> u16 {
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127 + 15;
    if exp <= 0 {
        return 0;
    }
    ((exp as u16) << 10) | ((bits >> 13) & 0x3FF) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(texel: Texel, white: Option<f32>) -> [u8; 32] {
        let picture = Picture { width: 1, height: 2, pixels: vec![[255, 128, 0], [255; 3]], corner: 0 };
        let mut data = [MaybeUninit::new(0xcc); 32];
        texel.write(&picture, &mut data, 16, white.map(f32::to_bits));
        // SAFETY: padding was initialized too.
        data.map(|b| unsafe { b.assume_init() })
    }

    #[test]
    fn format_and_pitch_are_respected() {
        let rgba = encoded(Texel::Rgba8, None);
        assert_eq!(&rgba[..4], &[255, 128, 0, 255]);
        assert_eq!(&rgba[4..16], &[0xcc; 12]);
        assert_eq!(&rgba[16..20], &[255; 4]);
        assert_eq!(&encoded(Texel::Bgra8, None)[..4], &[0, 128, 255, 255]);
        let ten = 1023u32 | (513 << 10) | (3 << 30);
        assert_eq!(&encoded(Texel::Rgb10a2, None)[..4], &ten.to_le_bytes());
        let linear = encoded(Texel::Rgba16f, None);
        assert_eq!(&linear[..8], &[0, 60, 232, 50, 0, 0, 0, 60]);
    }

    #[test]
    fn a_delayed_hdr_upload_uses_the_snapshotted_white() {
        for white in [203.0, 150.0] {
            let bytes = encoded(Texel::Rgb10a2, Some(white));
            assert_eq!(&bytes[..4], &crate::hdr::pq_word([255, 128, 0], white).to_le_bytes());
            assert_eq!(&bytes[16..20], &crate::hdr::pq_word([255; 3], white).to_le_bytes());
        }
    }
}
