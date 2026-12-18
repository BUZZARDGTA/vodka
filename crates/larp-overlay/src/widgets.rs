//! The pieces the panels share, each drawn into a rectangle it is given.

use crate::canvas::Canvas;
use crate::geometry::{Point, Rect};
use crate::theme::Theme;
use crate::{KeyHint, Vram};

/// The VODKA mark, a rounded square `size` wide.
pub fn logo(canvas: &mut Canvas, theme: &Theme, at: Point, size: f32) {
    let _ = (canvas, theme, at, size);
    todo!("widgets: logo")
}

/// A key cap, its left and middle at `at`; its width.
pub fn key_cap(canvas: &mut Canvas, theme: &Theme, at: Point, key: &str) -> f32 {
    let _ = (canvas, theme, at, key);
    todo!("widgets: key cap")
}

/// The caps of `hint` and what they do, from `at` (left, middle); the width.
pub fn key_hint(canvas: &mut Canvas, theme: &Theme, at: Point, hint: &KeyHint) -> f32 {
    let _ = (canvas, theme, at, hint);
    todo!("widgets: key hint")
}

/// The width [`key_hint`] takes.
pub fn key_hint_width(hint: &KeyHint) -> f32 {
    let _ = hint;
    todo!("widgets: key hint width")
}

/// A leaning accent slab, the mark of what is chosen.
pub fn accent_slab(canvas: &mut Canvas, theme: &Theme, rect: Rect) {
    let _ = (canvas, theme, rect);
    todo!("widgets: accent slab")
}

/// The parts of a stepper, shared by drawing and hit testing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StepperParts {
    pub previous: Rect,
    pub value: Rect,
    pub next: Rect,
}

pub fn stepper_parts(rect: Rect) -> StepperParts {
    let _ = rect;
    todo!("widgets: stepper parts")
}

/// What a stepper shows. `pips` is the chosen index and the count; up to
/// seven choices get a mark each.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stepper<'a> {
    pub value: &'a str,
    pub pips: (usize, usize),
    pub previous: bool,
    pub next: bool,
    /// The arrow under the pointer: -1, 1 or neither.
    pub hover: i8,
    /// Drawn on the selected row.
    pub selected: bool,
}

pub fn stepper(canvas: &mut Canvas, theme: &Theme, rect: Rect, stepper: &Stepper) {
    let _ = (canvas, theme, rect, stepper);
    todo!("widgets: stepper")
}

pub fn switch(canvas: &mut Canvas, theme: &Theme, rect: Rect, on: bool) {
    let _ = (canvas, theme, rect, on);
    todo!("widgets: switch")
}

/// A slider's track in `rect`, its knob at `fraction` (0 to 1).
pub fn slider(canvas: &mut Canvas, theme: &Theme, rect: Rect, fraction: f32) {
    let _ = (canvas, theme, rect, fraction);
    todo!("widgets: slider")
}

/// The fraction a pointer at `x` means on the slider in `rect`.
pub fn slider_fraction(rect: Rect, x: f32) -> f32 {
    let _ = (rect, x);
    todo!("widgets: slider fraction")
}

/// How a button looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonLook {
    Plain,
    /// A key binding: a button with a line around it.
    Key,
    /// Waiting for a key.
    Listening,
}

pub fn button(canvas: &mut Canvas, theme: &Theme, rect: Rect, label: &str, look: ButtonLook, hover: bool, selected: bool) {
    let _ = (canvas, theme, rect, label, look, hover, selected);
    todo!("widgets: button")
}

/// A thin bar filled to `fraction`.
pub fn meter(canvas: &mut Canvas, theme: &Theme, rect: Rect, fraction: f32, accent: bool) {
    let _ = (canvas, theme, rect, fraction, accent);
    todo!("widgets: meter")
}

/// The card's memory: its pools as segments from bright to dim, and a mark
/// at the target.
pub fn vram_bar(canvas: &mut Canvas, theme: &Theme, rect: Rect, vram: &Vram) {
    let _ = (canvas, theme, rect, vram);
    todo!("widgets: vram bar")
}

/// The colour of segment `index` of `count`, for a legend beside the bar.
pub fn segment_colour(theme: &Theme, index: usize, count: usize) -> crate::theme::Rgb {
    let _ = (theme, index, count);
    todo!("widgets: segment colour")
}
