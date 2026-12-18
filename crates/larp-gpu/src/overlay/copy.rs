//! D3D12 upload buffers and the copies into the swap chain's back buffer.

use std::sync::{Arc, Mutex, Weak};
use larp_overlay::Picture;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::encode::Texel;
use super::fit::{Fit, Room};
use super::places::{Place, PLACES};
use crate::host::Host;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Output {
    pub size: (u32, u32),
    pub format: DXGI_FORMAT,
    pub percent: Option<u32>,
    pub pq_white: Option<u32>,
}

impl Output {
    fn new(place: Place, size: (u32, u32), format: DXGI_FORMAT, white: Option<f32>) -> Self {
        let percent = (place == Place::Corner).then(super::panel_scale);
        let pq_white = if format == DXGI_FORMAT_R10G10B10A2_UNORM { white.map(f32::to_bits) } else { None };
        Self { size, format, percent, pq_white }
    }

    pub fn compatible(self, next: Self) -> bool {
        self == next || (self.pq_white.is_some() && next.pq_white.is_some()
            && Self { pq_white: next.pq_white, ..self } == next)
    }
}

struct Buffer {
    resource: ID3D12Resource,
    mapped: usize,
}

#[derive(Default)]
pub(super) struct Pool {
    bytes: usize,
    free: Vec<Buffer>,
}

/// The present paths retire their Arcs after their lists run. Only the last
/// reference returns the buffer, and closing the panel releases its pool.
pub(crate) struct Prepared {
    buffer: Option<Buffer>,
    pool: Weak<Mutex<Pool>>,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    strips: Vec<D3D12_BOX>,
    pub(super) fit: Fit,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        let Some(pool) = self.pool.upgrade() else { return };
        let f = self.footprint.Footprint;
        let mut pool = pool.lock().unwrap_or_else(|e| e.into_inner());
        if pool.bytes == f.RowPitch as usize * f.Height as usize && pool.free.len() < 2 {
            pool.free.push(self.buffer.take().unwrap());
        }
    }
}

fn strips(picture: &Picture) -> Vec<D3D12_BOX> {
    let mut boxes: Vec<D3D12_BOX> = Vec::new();
    for y in 0..picture.height {
        let span = picture.span(y);
        if span.is_empty() {
            continue;
        }
        if let Some(last) = boxes.last_mut()
            && last.left == span.start && last.right == span.end && last.bottom == y
        {
            last.bottom += 1;
        } else {
            boxes.push(D3D12_BOX {
                left: span.start, right: span.end, top: y, bottom: y + 1, front: 0, back: 1,
            });
        }
    }
    boxes
}

pub(super) fn prepare(
    host: &Host, pool: &Arc<Mutex<Pool>>, output: Output, picture: &Picture, fit: Fit,
) -> Option<Arc<Prepared>> {
    let texel = Texel::for_format(output.format)?;
    if picture.width + fit.x > output.size.0 || picture.height + fit.y > output.size.1 {
        return None;
    }
    let pitch = (picture.width as usize * texel.bytes()).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT as usize);
    let bytes = pitch * picture.height as usize;
    let spare = {
        let mut pool = pool.lock().unwrap_or_else(|e| e.into_inner());
        if pool.bytes != bytes {
            pool.bytes = bytes;
            pool.free.clear();
        }
        pool.free.pop()
    };
    let buffer = match spare {
        Some(buffer) => buffer,
        None => {
            let (resource, data) = host.upload_buffer(crate::hostmem::Pool::Upload, bytes as u64)?;
            Buffer { resource, mapped: data as usize }
        }
    };
    // SAFETY: the upload stays mapped for its lifetime. Only a new or fully
    // retired buffer can be here, with pitch bytes for each row.
    let to = unsafe { std::slice::from_raw_parts_mut(buffer.mapped as *mut _, bytes) };
    texel.write(picture, to, pitch, output.pq_white);
    let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: 0,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: output.format, Width: picture.width, Height: picture.height, Depth: 1, RowPitch: pitch as u32,
        },
    };
    Some(Arc::new(Prepared {
        buffer: Some(buffer), pool: Arc::downgrade(pool), footprint, strips: strips(picture), fit,
    }))
}

impl Prepared {
    fn record(&self, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource) {
        let buffer = &self.buffer.as_ref().unwrap().resource;
        let from = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer the location never releases.
            pResource: unsafe { std::mem::transmute_copy(buffer) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: self.footprint },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(back) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        // The 512-byte offset and 256-byte pitch alignments apply to the
        // whole footprint. Boxes within these uncompressed formats are in
        // texels, so even a one-pixel inset keeps the same aligned base.
        for strip in &self.strips {
            let (x, y) = (self.fit.x + strip.left, self.fit.y + strip.top);
            // SAFETY: the open list has back in COPY_DEST, the whole fitted
            // picture is in bounds and the caller retires the upload.
            unsafe { list.CopyTextureRegion(&to, x, y, 0, &from, Some(strip)) };
        }
    }
}

/// Called by both the ordinary and frame generation presents. Keep the
/// returned references until the submitted list has run.
pub(crate) fn record(
    host: &Host, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource,
    format: DXGI_FORMAT, width: u32, height: u32,
) -> Option<Vec<Arc<Prepared>>> {
    Texel::for_format(format)?;
    let mut uploads = Vec::new();
    let mut room = Room::default();
    let white = crate::hdr::hdr_active().then(crate::hdr::paper_white);
    let menu = super::menu_shown();
    for place in PLACES {
        // F10 covers the middle of the notices, and names the limiter itself.
        if menu && matches!(place, Place::Top | Place::Alert) {
            continue;
        }
        let output = Output::new(place, (width, height), format, white);
        let Some(panel) = place.panel(host, output, room) else { continue };
        panel.record(list, back);
        let f = panel.footprint.Footprint;
        match place {
            Place::Corner => (room.corner_right, room.corner_bottom) = (panel.fit.x + f.Width, panel.fit.y + f.Height),
            Place::Top => room.top_bottom = panel.fit.y + f.Height,
            Place::Middle | Place::Alert => {}
        }
        uploads.push(panel);
    }
    (!uploads.is_empty()).then_some(uploads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_strips_cover_exactly_the_requested_spans_and_coalesce_equal_rows() {
        for corner in [0, 1, 10, 24, 100] {
            let picture = Picture { width: 127, height: 85, corner, pixels: vec![] };
            let boxes = strips(&picture);
            let mut top = 0;
            let mut previous = None;
            for strip in boxes {
                assert_eq!(strip.top, top);
                assert!(strip.bottom > top && strip.bottom <= picture.height);
                assert_eq!((strip.front, strip.back), (0, 1));
                let span = strip.left..strip.right;
                assert_ne!(previous.as_ref(), Some(&span));
                for y in top..strip.bottom {
                    assert_eq!(picture.span(y), span);
                }
                previous = Some(span);
                top = strip.bottom;
            }
            assert_eq!(top, picture.height);
        }
    }

    #[test]
    fn scale_only_affects_f9_and_paper_white_only_affects_hdr10() {
        let size = (1920, 1080);
        let output = |place| Output::new(place, size, DXGI_FORMAT_R8G8B8A8_UNORM, None);
        for asked in [50, 75, 125, 200, 900, 100] {
            crate::overlay::ask_panel_scale(asked);
            for place in PLACES {
                let expected = (place == Place::Corner).then_some(asked.clamp(75, 200));
                assert_eq!(output(place).percent, expected);
                let hdr = |white| Output::new(place, size, DXGI_FORMAT_R10G10B10A2_UNORM, white);
                let old = hdr(Some(150.0));
                let new = hdr(Some(203.0));
                assert_ne!(old, new);
                assert_eq!(new.pq_white, Some(203.0f32.to_bits()));
                assert!(old.compatible(new));
                assert!(!old.compatible(hdr(None)));
                assert!(!old.compatible(Output { size: (1280, 720), ..new }));
                for format in [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT] {
                    assert_eq!(Output::new(place, size, format, Some(203.0)).pq_white, None);
                }
            }
        }
    }
}
