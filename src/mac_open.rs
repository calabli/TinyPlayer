//! Files opened from Finder or "Open With". macOS doesn't put them on the
//! command line: it sends an Apple Event to the running app, and winit doesn't
//! pass that on, so this installs its own handler.

use std::sync::{Mutex, OnceLock};

use eframe::egui;

static PENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());
static WAKE: OnceLock<egui::Context> = OnceLock::new();

/// Files received since the last call. Some arrive before the window exists.
pub fn take() -> Vec<String> {
    PENDING.lock().map(|mut p| std::mem::take(&mut *p)).unwrap_or_default()
}

/// Repaints with `ctx` when files arrive, so an idle window picks them up.
pub fn set_wake(ctx: egui::Context) {
    let _ = WAKE.set(ctx);
}

#[cfg(target_os = "macos")]
pub use imp::{install, set_titlebar_alpha, set_window_dark, system_dark};

#[cfg(not(target_os = "macos"))]
pub fn install() {}

#[cfg(not(target_os = "macos"))]
pub fn set_window_dark(_dark: bool) {}

#[cfg(not(target_os = "macos"))]
pub fn set_titlebar_alpha(_alpha: f32, _playing: bool) {}

#[cfg(target_os = "macos")]
mod imp {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject, NSObject};
    use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager, NSNotification, NSNotificationCenter, NSString};

    // Sent with msg_send!: the typed bindings need a whole extra CoreServices
    // crate just for these four-char codes.
    const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
    const OPEN_DOCUMENTS: u32 = u32::from_be_bytes(*b"odoc");
    const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "TinyPlayerOpenHandler"]
        struct OpenHandler;

        impl OpenHandler {
            #[unsafe(method(willFinishLaunching:))]
            fn will_finish_launching(&self, _note: &NSNotification) {
                let manager = NSAppleEventManager::sharedAppleEventManager();
                // SAFETY: the selector matches the method below, and `install`
                // keeps this object alive for the life of the process.
                let _: () = unsafe {
                    msg_send![
                        &*manager,
                        setEventHandler: self,
                        andSelector: sel!(handleOpen:withReply:),
                        forEventClass: CORE_EVENT_CLASS,
                        andEventID: OPEN_DOCUMENTS
                    ]
                };
            }

            #[unsafe(method(handleOpen:withReply:))]
            fn handle_open(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
                // SAFETY: takes a four-char code and returns a descriptor or nil.
                let list: Option<Retained<NSAppleEventDescriptor>> =
                    unsafe { msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT] };
                let Some(list) = list else { return };
                // Apple Event lists count from 1; a single-item descriptor has count 0.
                let count = list.numberOfItems();
                let paths: Vec<String> = if count > 0 {
                    (1..=count)
                        .filter_map(|i| Some(list.descriptorAtIndex(i)?.fileURLValue()?.path()?.to_string()))
                        .collect()
                } else {
                    list.fileURLValue().and_then(|u| u.path()).map(|p| p.to_string()).into_iter().collect()
                };
                if let Ok(mut pending) = super::PENDING.lock() {
                    pending.extend(paths);
                }
                if let Some(ctx) = super::WAKE.get() {
                    ctx.request_repaint();
                }
            }
        }
    );

    /// Call before the event loop starts. The handler goes in while the app
    /// finishes launching: AppKit overwrites one installed earlier, and the
    /// event for the file that launched the app arrives right after.
    pub fn install() {
        let Some(mtm) = MainThreadMarker::new() else { return };
        // SAFETY: NSObject's plain `init` is enough for this field-less class.
        let handler: Retained<OpenHandler> = unsafe { msg_send![OpenHandler::alloc(mtm), init] };
        let name = NSString::from_str("NSApplicationWillFinishLaunchingNotification");
        // SAFETY: the selector matches the method above, and the object is
        // leaked below, so it outlives the registration.
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &handler,
                sel!(willFinishLaunching:),
                Some(&name),
                None,
            );
        }
        std::mem::forget(handler);
    }

    /// Whether macOS itself is in Dark Mode. Read from the user's defaults, not
    /// from the window: `set_window_dark` overrides the window's appearance, so
    /// that would only report what this app forced.
    pub fn system_dark() -> Option<bool> {
        let class = AnyClass::get(c"NSUserDefaults")?;
        let key = NSString::from_str("AppleInterfaceStyle");
        // SAFETY: standard Foundation selectors; the string is only read here.
        unsafe {
            let defaults: *mut AnyObject = msg_send![class, standardUserDefaults];
            if defaults.is_null() {
                return None;
            }
            let style: *mut NSString = msg_send![defaults, stringForKey: &*key];
            // Absent in Light Mode, "Dark" in Dark Mode.
            Some(!style.is_null() && (*style).to_string() == "Dark")
        }
    }

    /// Forces macOS windows to render a QuickTime-style dark graphite (or light)
    /// titlebar, even when macOS itself is in Light Mode.
    pub fn set_window_dark(dark: bool) {
        let Some(_) = MainThreadMarker::new() else { return };
        let Some(ns_app_cls) = AnyClass::get(c"NSApplication") else { return };
        let Some(ns_appearance_cls) = AnyClass::get(c"NSAppearance") else { return };
        let Some(ns_color_cls) = AnyClass::get(c"NSColor") else { return };
        let name = NSString::from_str(if dark {
            "NSAppearanceNameDarkAqua"
        } else {
            "NSAppearanceNameAqua"
        });
        // SAFETY: called on main thread with standard AppKit selectors.
        unsafe {
            let app: *mut AnyObject = msg_send![ns_app_cls, sharedApplication];
            if app.is_null() {
                return;
            }
            let appearance: *mut AnyObject = msg_send![ns_appearance_cls, appearanceNamed: &*name];
            if !appearance.is_null() {
                let _: () = msg_send![app, setAppearance: appearance];
            }
            let (r, g, b): (f64, f64, f64) = if dark {
                (0x16 as f64 / 255.0, 0x16 as f64 / 255.0, 0x18 as f64 / 255.0)
            } else {
                (0xF5 as f64 / 255.0, 0xF5 as f64 / 255.0, 0xF7 as f64 / 255.0)
            };
            let bg: *mut AnyObject = msg_send![
                ns_color_cls,
                colorWithSRGBRed: r,
                green: g,
                blue: b,
                alpha: 1.0f64
            ];
            let windows: *mut AnyObject = msg_send![app, windows];
            if windows.is_null() {
                return;
            }
            let count: usize = msg_send![windows, count];
            for i in 0..count {
                let win: *mut AnyObject = msg_send![windows, objectAtIndex: i];
                if win.is_null() {
                    continue;
                }
                if !appearance.is_null() {
                    let _: () = msg_send![win, setAppearance: appearance];
                }
                let _: () = msg_send![win, setTitlebarAppearsTransparent: true];
                if !bg.is_null() {
                    let _: () = msg_send![win, setBackgroundColor: bg];
                }
            }
        }
    }

    /// Smoothly fades the native macOS titlebar (traffic lights + title) in or
    /// out during playback, matching QuickTime Player without resizing the window.
    pub fn set_titlebar_alpha(alpha: f32, playing: bool) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static LAST: AtomicU32 = AtomicU32::new(u32::MAX);

        let a = alpha.clamp(0.0, 1.0);
        let key = ((a * 100.0).round() as u32) | (u32::from(playing) << 16);
        if LAST.swap(key, Ordering::Relaxed) == key {
            return;
        }
        let Some(_) = MainThreadMarker::new() else { return };
        let Some(ns_app_cls) = AnyClass::get(c"NSApplication") else { return };
        let Some(ns_color_cls) = AnyClass::get(c"NSColor") else { return };
        // SAFETY: called on main thread with standard AppKit selectors.
        unsafe {
            let app: *mut AnyObject = msg_send![ns_app_cls, sharedApplication];
            if app.is_null() {
                return;
            }
            let windows: *mut AnyObject = msg_send![app, windows];
            if windows.is_null() {
                return;
            }
            let bg: *mut AnyObject = if playing {
                let c = (0x16 as f64 / 255.0) * f64::from(a);
                let b = (0x18 as f64 / 255.0) * f64::from(a);
                msg_send![ns_color_cls, colorWithSRGBRed: c, green: c, blue: b, alpha: 1.0f64]
            } else {
                std::ptr::null_mut()
            };
            let count: usize = msg_send![windows, count];
            for i in 0..count {
                let win: *mut AnyObject = msg_send![windows, objectAtIndex: i];
                if win.is_null() {
                    continue;
                }
                // NSWindowCloseButton == 0; its superview is NSTitlebarView,
                // whose superview is NSTitlebarContainerView.
                let close_btn: *mut AnyObject = msg_send![win, standardWindowButton: 0usize];
                if !close_btn.is_null() {
                    let tb_view: *mut AnyObject = msg_send![close_btn, superview];
                    if !tb_view.is_null() {
                        let container: *mut AnyObject = msg_send![tb_view, superview];
                        let target = if !container.is_null() { container } else { tb_view };
                        let _: () = msg_send![target, setAlphaValue: f64::from(a)];
                        // AppKit still sends clicks to a view with alpha 0,
                        // so the faded buttons are hidden too.
                        let _: () = msg_send![target, setHidden: a <= 0.01];
                    }
                }
                if !bg.is_null() {
                    let _: () = msg_send![win, setBackgroundColor: bg];
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_empties_the_queue() {
        PENDING.lock().unwrap().push("/a.mp4".to_string());
        assert_eq!(take(), ["/a.mp4"]);
        assert!(take().is_empty());
    }
}
