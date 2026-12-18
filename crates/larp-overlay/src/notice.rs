//! What shows at the top of the picture: a warning, the limiter bar and the
//! shaders' progress.

use crate::canvas::Picture;
use crate::geometry::Size;
use crate::theme::Theme;
use crate::{KeyHint, Limiter};

#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// Something hurts the frame rate, and what helps.
    Warning { headline: String, detail: String, keys: Vec<KeyHint> },
    /// What limits the frame rate, on one line.
    Limiter(Limiter),
    /// Work before or during play, with a bar while its length is known.
    Progress { headline: String, detail: Option<String>, done: Option<(u64, u64)>, warning: Option<String> },
}

impl Notice {
    /// The size with room for a panel at most `most` wide. A warning that
    /// does not fit on its usual width wraps.
    pub fn size(&self, most: f32) -> Size {
        let _ = most;
        todo!("notice: size")
    }

    pub fn draw(&self, theme: &Theme, scale: f32, most: f32) -> Picture {
        let _ = (theme, scale, most);
        todo!("notice: draw")
    }
}
