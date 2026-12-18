//! Host-side panels copied onto the completed back buffer, including frame
//! generation presents. While hidden, the present only reads one flag.
//! F9 and F10 share a drawing worker. The small notices fit around the
//! panels actually copied on this frame.

pub mod advisor;
mod copy;
mod encode;
mod fit;
pub mod perf;
mod places;

pub use perf::settings_stats;
pub use places::{hide, settings_point, settings_point_is_current, show_settings};
pub(crate) use copy::record;
pub(crate) use places::{hide_alert, hide_corner, hide_top, menu_shown, show_notice, show_perf, show_progress, shown, top_shown};

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

/// The version of the running `vodka.exe`, for the panels. Set once at start.
static VERSION: OnceLock<String> = OnceLock::new();

pub fn set_version(version: &str) {
    let _ = VERSION.set(version.to_owned());
}

pub fn version() -> &'static str {
    VERSION.get().map_or("", String::as_str)
}

static PANEL_PERCENT: AtomicU32 = AtomicU32::new(100);

/// Resize the F9 panel on its next drawing, within 75% to 200%.
pub fn ask_panel_scale(percent: u32) {
    PANEL_PERCENT.store(percent.clamp(75, 200), Ordering::Relaxed);
}

/// The requested F9 size before fitting the panel to the output.
pub fn panel_scale() -> u32 {
    PANEL_PERCENT.load(Ordering::Relaxed)
}
