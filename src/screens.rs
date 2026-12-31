//! The screens and the room windows have on them, which egui doesn't tell:
//! it only knows how large the window's own screen is.

use eframe::egui::{Pos2, Rect, Vec2, pos2, vec2};

/// In the units windows are placed with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub full: Rect,
    /// Without the taskbar, or the menu bar and the Dock.
    pub work: Rect,
}

/// How much of a window's top has to be on a screen to drag it by.
const GRIP: Vec2 = vec2(96.0, 16.0);
/// The part of a window's top that takes the drag.
const TITLE_H: f32 = 32.0;

/// The screen most of `window` is on, or else the nearest one.
pub fn of(window: Rect, screens: &[Screen]) -> Option<Screen> {
    let overlap = |s: &Screen| {
        let both = s.full.intersect(window);
        if both.is_positive() { both.area() } else { 0.0 }
    };
    let most = screens.iter().copied().max_by(|a, b| overlap(a).total_cmp(&overlap(b)))?;
    if overlap(&most) > 0.0 {
        return Some(most);
    }
    let away = |s: &Screen| s.full.distance_to_pos(window.center());
    screens.iter().copied().min_by(|a, b| away(a).total_cmp(&away(b)))
}

/// Whether the top of `window` can be got hold of on one of `screens`.
/// True as well when nothing is known about them.
pub fn reachable(window: Rect, screens: &[Screen]) -> bool {
    let top = Rect::from_min_size(window.min, vec2(window.width(), TITLE_H));
    screens.is_empty() || screens.iter().any(|s| {
        let both = s.work.intersect(top);
        both.width() >= GRIP.x && both.height() >= GRIP.y
    })
}

/// Where `window` belongs instead when it can't be reached: on the nearest
/// screen, no larger than fits there.
pub fn brought_back(window: Rect, screens: &[Screen]) -> Option<Rect> {
    if reachable(window, screens) {
        return None;
    }
    let work = of(window, screens)?.work;
    let size = window.size().min(work.size());
    let at = |v: f32, lo: f32, hi: f32| v.min(hi).max(lo);
    let min = pos2(at(window.min.x, work.min.x, work.max.x - size.x), at(window.min.y, work.min.y, work.max.y - size.y));
    Some(Rect::from_min_size(min, size))
}

/// The bottom right corner of `work`, `margin` away from its edges, for
/// something of `size`.
pub fn corner(work: Rect, size: Vec2, margin: f32) -> Pos2 {
    work.max - size - Vec2::splat(margin)
}

/// All screens; empty where they can't be told. Only on the main thread.
#[cfg(target_os = "macos")]
pub fn list(_pixels_per_point: f32) -> Vec<Screen> {
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{MainThreadMarker, msg_send};
    use objc2_foundation::NSRect;

    let (Some(_), Some(class)) = (MainThreadMarker::new(), AnyClass::get(c"NSScreen")) else { return Vec::new() };
    // SAFETY: on the main thread, and every selector exists on these classes.
    let frames: Vec<(NSRect, NSRect)> = unsafe {
        let screens: *mut AnyObject = msg_send![class, screens];
        if screens.is_null() {
            return Vec::new();
        }
        let count: usize = msg_send![screens, count];
        (0..count).map(|i| {
            let screen: *mut AnyObject = msg_send![screens, objectAtIndex: i];
            (msg_send![screen, frame], msg_send![screen, visibleFrame])
        }).collect()
    };
    // AppKit counts up from the bottom of the first screen, windows are
    // placed counting down from its top.
    let Some(height) = frames.first().map(|(full, _)| full.size.height) else { return Vec::new() };
    let flip = |r: NSRect| Rect::from_min_size(
        pos2(r.origin.x as f32, (height - r.origin.y - r.size.height) as f32),
        vec2(r.size.width as f32, r.size.height as f32),
    );
    frames.into_iter().map(|(full, work)| Screen { full: flip(full), work: flip(work) }).collect()
}

#[cfg(windows)]
pub fn list(pixels_per_point: f32) -> Vec<Screen> {
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Area {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }
    #[repr(C)]
    #[derive(Default)]
    struct MonitorInfo {
        size: u32,
        full: Area,
        work: Area,
        flags: u32,
    }
    type Found = unsafe extern "system" fn(isize, isize, *mut Area, isize) -> i32;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumDisplayMonitors(hdc: isize, clip: *const Area, found: Found, data: isize) -> i32;
        fn GetMonitorInfoW(monitor: isize, info: *mut MonitorInfo) -> i32;
    }

    unsafe extern "system" fn found(monitor: isize, _hdc: isize, _area: *mut Area, data: isize) -> i32 {
        let mut info = MonitorInfo { size: size_of::<MonitorInfo>() as u32, ..Default::default() };
        // SAFETY: `info` has the size it states, and `data` is the list below,
        // which nothing else uses during the enumeration.
        unsafe {
            if GetMonitorInfoW(monitor, &mut info) != 0 {
                (*(data as *mut Vec<(Area, Area)>)).push((info.full, info.work));
            }
        }
        1
    }

    let mut areas: Vec<(Area, Area)> = Vec::new();
    // SAFETY: the callback only runs during the call, while `areas` lives.
    unsafe { EnumDisplayMonitors(0, std::ptr::null(), found, &raw mut areas as isize) };
    // Windows are placed in points of the screen they're on now.
    let rect = |a: Area| {
        let at = |x: i32, y: i32| pos2(x as f32 / pixels_per_point, y as f32 / pixels_per_point);
        Rect::from_min_max(at(a.left, a.top), at(a.right, a.bottom))
    };
    areas.into_iter().map(|(full, work)| Screen { full: rect(full), work: rect(work) }).collect()
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn list(_pixels_per_point: f32) -> Vec<Screen> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(x: f32, y: f32, w: f32, h: f32) -> Screen {
        let full = Rect::from_min_size(pos2(x, y), vec2(w, h));
        Screen { full, work: Rect::from_min_max(full.min + vec2(0.0, 25.0), full.max - vec2(0.0, 70.0)) }
    }

    fn window(x: f32, y: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(800.0, 500.0))
    }

    #[test]
    fn a_window_from_a_screen_that_is_gone_comes_back() {
        let laptop = [screen(0.0, 0.0, 1440.0, 900.0)];
        assert_eq!(brought_back(window(100.0, 100.0), &laptop), None);
        // Partly out, but its top can still be dragged.
        assert_eq!(brought_back(window(1300.0, 600.0), &laptop), None);
        let back = brought_back(window(1600.0, 200.0), &laptop).unwrap();
        assert_eq!(back, window(640.0, 200.0));
        assert!(reachable(back, &laptop));
        // Below the bottom, and larger than what's left.
        let large = Rect::from_min_size(pos2(-3000.0, 2000.0), vec2(2560.0, 1400.0));
        assert_eq!(brought_back(large, &laptop), Some(laptop[0].work));
    }

    #[test]
    fn far_screens_to_the_left_and_above_are_as_good_as_any() {
        let screens = [screen(0.0, 0.0, 1440.0, 900.0), screen(-3840.0, -1200.0, 3840.0, 2160.0)];
        assert_eq!(brought_back(window(-3500.0, -900.0), &screens), None);
        assert_eq!(of(window(-3500.0, -900.0), &screens), Some(screens[1]));
        assert_eq!(of(window(-100.0, 100.0), &screens), Some(screens[0]), "most of it is here");
        assert_eq!(of(window(5000.0, 100.0), &screens), Some(screens[0]), "the nearest");
    }

    #[test]
    fn nothing_moves_when_the_screens_are_unknown() {
        assert_eq!(brought_back(window(9000.0, 9000.0), &[]), None);
        assert_eq!(of(window(0.0, 0.0), &[]), None);
    }

    #[test]
    fn the_corner_is_on_the_same_screen_and_above_the_taskbar() {
        let s = screen(1440.0, -200.0, 1920.0, 1080.0);
        let at = corner(s.work, vec2(400.0, 225.0), 20.0);
        assert_eq!(at, pos2(1440.0 + 1920.0 - 420.0, 880.0 - 70.0 - 245.0));
    }
}
