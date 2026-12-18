//! The settings menu's share of the window's mouse messages.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};

use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

use crate::modules::gameinput::mnk;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Pointer {
    pub at: [f32; 2],
    pub moved: bool,
    pub down: bool,
    pub pressed: bool,
    pub released: bool,
    pub wheel: i32,
}

#[derive(Default)]
struct Input {
    next: Pointer,
    edges: VecDeque<Pointer>,
    wheel_rest: i32,
}

impl Input {
    fn drain(&mut self) -> Pointer {
        let p = self.next;
        self.next = Pointer { at: p.at, down: p.down, ..Pointer::default() };
        p
    }

    fn take(&mut self) -> Pointer {
        self.edges.pop_front().unwrap_or_else(|| self.drain())
    }

    fn cancel(&mut self) {
        let released = self.next.down || self.next.released || !self.edges.is_empty();
        self.edges.clear();
        self.wheel_rest = 0;
        self.next = Pointer { at: self.next.at, released, ..Pointer::default() };
    }

    fn queue(&mut self) {
        let edge = self.drain();
        self.edges.push_back(edge);
    }

    fn scroll(&mut self, delta: i16) {
        // The menu handles one action per poll. Keep a click and a turn
        // in order, even if they both arrived during the same frame.
        if self.next.pressed || self.next.released {
            self.queue();
        }
        self.wheel_rest -= i32::from(delta);
        self.next.wheel += self.wheel_rest / 120;
        self.wheel_rest %= 120;
    }

    fn event(&mut self, message: u32, at: [f32; 2]) {
        let at = at.map(|v| v.clamp(0.0, 1.0));
        let press = matches!(message, wm::WM_LBUTTONDOWN | wm::WM_LBUTTONDBLCLK);
        // Coalesce motion, but never move a press onto a different control
        // or merge the end of one drag with the start of the next.
        let moved = at != self.next.at;
        if (moved && (self.next.pressed || self.next.released))
            || (press && (self.next.released || self.next.wheel != 0))
        {
            self.queue();
        }
        self.next.at = at;
        self.next.moved |= moved;
        if press && !self.next.down {
            self.next.pressed = true;
            self.next.down = true;
        } else if message == wm::WM_LBUTTONUP && self.next.down {
            self.next.released = true;
            self.next.down = false;
        }
    }
}

fn input() -> MutexGuard<'static, Option<Input>> {
    static INPUT: Mutex<Option<Input>> = Mutex::new(None);
    INPUT.lock().unwrap_or_else(|e| e.into_inner())
}

fn foreground() -> Option<HWND> {
    let mut pid = 0;
    // SAFETY: plain queries with stack storage for the process ID.
    unsafe {
        let hwnd = wm::GetForegroundWindow();
        (!hwnd.is_null() && wm::GetWindowThreadProcessId(hwnd, &mut pid) != 0 && pid == std::process::id())
            .then_some(hwnd)
    }
}

fn normalize(point: POINT, rect: RECT) -> [f32; 2] {
    [point.x as f32 / rect.right as f32, point.y as f32 / rect.bottom as f32]
}

fn client(hwnd: HWND) -> Option<RECT> {
    let mut rect = RECT::default();
    // SAFETY: plain query on our foreground window, with a writable RECT.
    (unsafe { wm::GetClientRect(hwnd, &mut rect) } != 0 && rect.right > 0 && rect.bottom > 0).then_some(rect)
}

fn cursor(hwnd: HWND) -> Option<[f32; 2]> {
    let mut point = POINT::default();
    let rect = client(hwnd)?;
    // SAFETY: both calls write to a live point in the same DPI context.
    unsafe {
        (wm::GetCursorPos(&mut point) != 0 && ScreenToClient(hwnd, &mut point) != 0)
            .then(|| normalize(point, rect))
    }
}

pub(crate) fn cancel() {
    if let Some(state) = input().as_mut() {
        state.cancel();
    }
}

pub(crate) fn window_message(hwnd: HWND, message: u32, wparam: usize, lparam: isize) {
    if foreground() != Some(hwnd) {
        return;
    }
    // Move and button coordinates are already client-relative. The wheel
    // carries screen coordinates and scrolls the list regardless of hover.
    if message == wm::WM_MOUSEWHEEL {
        if let Some(state) = input().as_mut() {
            state.scroll((wparam >> 16) as i16);
        }
    } else if let Some(rect) = client(hwnd) && let Some(state) = input().as_mut() {
        let point = POINT { x: lparam as i16 as i32, y: (lparam >> 16) as i16 as i32 };
        state.event(message, normalize(point, rect));
    }
}

pub(crate) fn take() -> Option<Pointer> {
    let Some(hwnd) = foreground() else {
        cancel();
        return None;
    };
    let mut guard = input();
    let state = guard.as_mut()?;
    // Don't capture the desktop. A drag can leave the client and release
    // there, in which case the window receives neither the move nor the up.
    if state.next.down && let Some(at) = cursor(hwnd) {
        if at.iter().any(|&v| !(0.0..1.0).contains(&v)) {
            state.event(wm::WM_MOUSEMOVE, at);
        }
        if !mnk::os_button_down(1) {
            state.event(wm::WM_LBUTTONUP, state.next.at);
        }
    }
    Some(state.take())
}

pub(crate) fn set_open(open: bool) {
    let state = open.then(|| {
        let at = foreground().and_then(cursor).unwrap_or_default().map(|v| v.clamp(0.0, 1.0));
        Input { next: Pointer { at, ..Pointer::default() }, ..Input::default() }
    });
    *input() = state;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_is_relative_to_the_client_in_its_own_units() {
        for (right, bottom) in [(1280, 720), (1920, 1080), (2560, 1080), (800, 800)] {
            let rect = RECT { right, bottom, ..RECT::default() };
            let at = POINT { x: right / 4, y: bottom / 2 };
            assert_eq!(normalize(at, rect), [0.25, 0.5]);
        }
    }

    #[test]
    fn click_between_polls_keeps_its_position_and_both_edges() {
        let mut input = Input::default();
        let here = [0.25, 0.5];
        input.event(wm::WM_LBUTTONDOWN, here);
        input.event(wm::WM_LBUTTONUP, here);
        input.event(wm::WM_MOUSEMOVE, [0.75, 0.5]);
        let p = input.take();
        assert_eq!(p.at, here);
        assert!(p.pressed && p.released && !p.down);
        let p = input.take();
        assert!(p.moved && !p.pressed && !p.released);
        input.event(wm::WM_MOUSEMOVE, p.at);
        assert!(!input.take().moved);
    }

    #[test]
    fn drag_starts_at_press_and_ends_at_release_even_across_a_hitch() {
        let mut input = Input::default();
        input.event(wm::WM_LBUTTONDOWN, [0.25, 0.5]);
        input.event(wm::WM_MOUSEMOVE, [0.5; 2]);
        let p = input.take();
        assert!(p.pressed && p.down && !p.released);
        assert_eq!(p.at, [0.25, 0.5]);
        let p = input.take();
        assert_eq!(p.at, [0.5; 2]);
        assert!(p.down && p.moved && !p.pressed);
        assert!(input.take().down);
        input.event(wm::WM_LBUTTONUP, [0.9, 0.5]);
        let p = input.take();
        assert_eq!(p.at, [0.9, 0.5]);
        assert!(p.released && !p.down);
    }

    #[test]
    fn wheel_keeps_partial_notches_across_polls_and_clicks() {
        let mut input = Input::default();
        input.scroll(-30);
        assert_eq!(input.take().wheel, 0);
        input.scroll(-90);
        input.scroll(-240);
        input.event(wm::WM_LBUTTONDOWN, [0.5; 2]);
        input.event(wm::WM_LBUTTONUP, [0.5; 2]);
        input.scroll(120);
        assert_eq!(input.take().wheel, 3);
        assert!(input.take().pressed);
        assert_eq!(input.take().wheel, -1);
        assert_eq!(input.take().wheel, 0);
    }

    #[test]
    fn holds_from_before_open_or_focus_loss_do_not_start_a_gesture() {
        let mut input = Input::default();
        let here = [0.3, 0.4];
        input.event(wm::WM_MOUSEMOVE, here);
        input.event(wm::WM_LBUTTONUP, here);
        let p = input.take();
        assert!(!p.down && !p.pressed && !p.released);
        input.event(wm::WM_LBUTTONDOWN, here);
        assert!(input.take().down);
        input.scroll(180);
        input.cancel();
        let p = input.take();
        assert!(p.released && !p.pressed && !p.down && p.wheel == 0);
        input.event(wm::WM_LBUTTONUP, here);
        input.scroll(60);
        assert_eq!(input.take(), Pointer { at: here, ..Pointer::default() });
    }
}
