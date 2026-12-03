//! Colors, fonts and egui style for the tech-minimal look.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use eframe::egui::{self, Color32, FontData, FontDefinitions, FontFamily, Mesh, Rect, Stroke, epaint::Vertex, pos2};

const BG: Color32 = Color32::from_rgb(0x16, 0x16, 0x18);
const PANEL: Color32 = Color32::from_rgb(0x1E, 0x1E, 0x20);
const SURFACE: Color32 = Color32::from_rgb(0x2C, 0x2C, 0x2E);
pub const ACCENT: Color32 = Color32::from_rgb(0x0A, 0x84, 0xFF);
const SWITCH_ON_DARK: Color32 = Color32::from_rgb(0x30, 0xD1, 0x58);
pub const TEXT: Color32 = Color32::from_rgb(0xF5, 0xF5, 0xF7);
pub const TEXT_2: Color32 = Color32::from_rgb(0xA1, 0xA1, 0xA6);
pub const TEXT_3: Color32 = Color32::from_rgb(0x63, 0x63, 0x66);
const LINE: Color32 = Color32::from_rgb(0x36, 0x36, 0x38);

const LIGHT_BG: Color32 = Color32::from_rgb(0xF5, 0xF5, 0xF7);
const LIGHT_PANEL: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
const LIGHT_SURFACE: Color32 = Color32::from_rgb(0xE5, 0xE5, 0xEA);
const SWITCH_ON_LIGHT: Color32 = Color32::from_rgb(0x34, 0xC7, 0x59);
const LIGHT_TEXT: Color32 = Color32::from_rgb(0x1D, 0x1D, 0x1F);
const LIGHT_TEXT_2: Color32 = Color32::from_rgb(0x6E, 0x6E, 0x73);
const LIGHT_TEXT_3: Color32 = Color32::from_rgb(0xAE, 0xAE, 0xB2);
const LIGHT_LINE: Color32 = Color32::from_rgb(0xD2, 0xD2, 0xD7);

/// Only the library, the settings window and the empty page follow the theme.
/// The player's chrome sits on top of video, so it stays dark.
static LIGHT: AtomicBool = AtomicBool::new(false);
/// 0 = not sent yet, 1 = dark, 2 = light.
static WINDOW_THEME: AtomicU8 = AtomicU8::new(0);

fn pick(dark: Color32, light: Color32) -> Color32 {
    if LIGHT.load(Ordering::Relaxed) { light } else { dark }
}

pub fn bg() -> Color32 {
    pick(BG, LIGHT_BG)
}

pub fn panel() -> Color32 {
    pick(PANEL, LIGHT_PANEL)
}

pub fn surface() -> Color32 {
    pick(SURFACE, LIGHT_SURFACE)
}

pub fn switch_on() -> Color32 {
    pick(SWITCH_ON_DARK, SWITCH_ON_LIGHT)
}

pub fn text() -> Color32 {
    pick(TEXT, LIGHT_TEXT)
}

pub fn text_2() -> Color32 {
    pick(TEXT_2, LIGHT_TEXT_2)
}

pub fn text_3() -> Color32 {
    pick(TEXT_3, LIGHT_TEXT_3)
}

pub fn line() -> Color32 {
    pick(LINE, LIGHT_LINE)
}

/// A faint wash for hovered or raised surfaces.
pub fn tint(alpha: u8) -> Color32 {
    if LIGHT.load(Ordering::Relaxed) {
        Color32::from_black_alpha(alpha)
    } else {
        Color32::from_white_alpha(alpha)
    }
}

pub fn is_light() -> bool {
    LIGHT.load(Ordering::Relaxed)
}

/// `choice` is the saved setting: "dark", "light" or "system".
/// The OS's own light/dark choice, for the "system" setting. The window can't
/// say: `sync_window_theme` forces its appearance during playback, after which
/// the theme winit reports is the forced one. Read about once a second; None
/// where the OS can't be asked, and `reported` is used instead.
pub fn os_theme(reported: Option<egui::Theme>) -> Option<egui::Theme> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static CACHE: Mutex<Option<(Instant, Option<bool>)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let dark = match *cache {
        Some((at, dark)) if at.elapsed() < Duration::from_secs(1) => dark,
        _ => {
            let dark = os_dark();
            *cache = Some((Instant::now(), dark));
            dark
        }
    };
    match dark {
        Some(true) => Some(egui::Theme::Dark),
        Some(false) => Some(egui::Theme::Light),
        None => reported,
    }
}

#[cfg(target_os = "macos")]
fn os_dark() -> Option<bool> {
    crate::mac_open::system_dark()
}

/// Apps follow `AppsUseLightTheme` (absent means light).
#[cfg(windows)]
fn os_dark() -> Option<bool> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;
    let mut value: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: the buffer is a u32 and `size` says so.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&raw mut size),
        )
    };
    Some(status.is_ok() && value == 0)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn os_dark() -> Option<bool> {
    None
}

pub fn wants_light(choice: &str, system: Option<egui::Theme>) -> bool {
    match choice {
        "light" => true,
        "system" => system == Some(egui::Theme::Light),
        _ => false,
    }
}

/// Semi-transparent black used behind overlays.
pub fn scrim(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(0, 0, 0, alpha)
}

/// Translucent macOS Liquid Glass graphite surface for floating overlays.
pub fn glass(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(28, 28, 30, alpha)
}

/// Razor-thin 0.5px specular hairline border for floating glass panels.
pub fn glass_stroke() -> Stroke {
    Stroke::new(0.5, Color32::from_white_alpha(44))
}

pub fn accent_alpha(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(0x0A, 0x84, 0xFF, alpha)
}

pub fn accent_stroke(alpha: u8) -> Stroke {
    Stroke::new(1.0, accent_alpha(alpha))
}

/// Hardware-smooth vertical linear gradient quad.
pub fn vertical_gradient(p: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    let uv = pos2(0.0, 0.0);
    mesh.vertices.push(Vertex { pos: rect.left_top(), uv, color: top });
    mesh.vertices.push(Vertex { pos: rect.right_top(), uv, color: top });
    mesh.vertices.push(Vertex { pos: rect.right_bottom(), uv, color: bottom });
    mesh.vertices.push(Vertex { pos: rect.left_bottom(), uv, color: bottom });
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    p.add(egui::Shape::mesh(mesh));
}

pub fn apply(ctx: &egui::Context, light: bool) {
    install_fonts(ctx);
    set_light(ctx, light);
}

pub fn set_light(ctx: &egui::Context, light: bool) {
    LIGHT.store(light, Ordering::Relaxed);
    ctx.all_styles_mut(|style| {
        style.visuals = if light { egui::Visuals::light() } else { egui::Visuals::dark() };
        style.visuals.panel_fill = bg();
        style.visuals.window_fill = panel();
        style.visuals.override_text_color = Some(text());
        style.interaction.tooltip_delay = 0.3;
    });
}

/// Keeps the OS native titlebar dark (like QuickTime) whenever dark mode is
/// active or video is playing, and light only on light-themed library/welcome.
pub fn sync_window_theme(ctx: &egui::Context, dark: bool) {
    let want = if dark { 1 } else { 2 };
    if WINDOW_THEME.swap(want, Ordering::Relaxed) != want {
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(if dark {
            egui::SystemTheme::Dark
        } else {
            egui::SystemTheme::Light
        }));
        crate::mac_open::set_window_dark(dark);
    }
}

/// egui's built-in fonts have no CJK glyphs, so add a system font as a
/// fallback instead of bundling one (keeps the binary small).
fn install_fonts(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions());
}

fn font_definitions() -> FontDefinitions {
    let candidates: &[(&str, u32)] = if cfg!(target_os = "windows") {
        &[
            ("C:\\Windows\\Fonts\\msyh.ttc", 0),
            ("C:\\Windows\\Fonts\\msyh.ttf", 0),
            ("C:\\Windows\\Fonts\\simhei.ttf", 0),
        ]
    } else if cfg!(target_os = "macos") {
        &[
            ("/System/Library/Fonts/PingFang.ttc", 0),
            ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
            ("/System/Library/Fonts/STHeiti Light.ttc", 0),
        ]
    } else {
        &[("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 0)]
    };

    let mut fonts = FontDefinitions::default();
    for (path, index) in candidates {
        // Memory-map instead of reading: CJK fonts are ~20 MB, and only the
        // glyph pages actually used get loaded (and they're shared, not private).
        let Ok(file) = std::fs::File::open(path) else { continue };
        // SAFETY: system font files aren't modified while we run.
        if let Ok(map) = unsafe { memmap2::Mmap::map(&file) } {
            let data = FontData::from_blob(Arc::new(map), *index);
            fonts.font_data.insert("cjk".into(), Arc::new(data));
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                fonts.families.entry(family).or_default().push("cjk".into());
            }
            let shift = cjk_baseline_shift(&fonts);
            if let Some(data) = fonts.font_data.get_mut("cjk") {
                Arc::make_mut(data).tweak.y_offset_factor = shift;
            }
            break;
        }
    }
    fonts
}

/// egui sets a fallback font's glyphs on that font's own baseline, which for
/// PingFang sits about a quarter of the font size above the Latin one, so mixed
/// labels like "VR" next to Chinese came out uneven. Measure once how far an
/// ideograph's middle is from a capital's (it differs per font) and return it
/// as a fraction of the font size, so the two share a center line.
fn cjk_baseline_shift(fonts: &FontDefinitions) -> f32 {
    const SIZE: f32 = 100.0;
    let mut probe = egui::epaint::text::Fonts::new(Default::default(), fonts.clone());
    let galley = probe.with_pixels_per_point(1.0).layout_no_wrap("H\u{4E2D}".into(), egui::FontId::proportional(SIZE), Color32::WHITE);
    let centers: Vec<f32> = galley
        .rows
        .first()
        .map(|r| r.glyphs.iter().map(|g| g.pos.y + g.uv_rect.offset.y + g.uv_rect.size.y / 2.0).collect())
        .unwrap_or_default();
    match centers[..] {
        [latin, cjk] => ((latin - cjk) / SIZE).clamp(-0.4, 0.4),
        _ => 0.0,
    }
}

/// Prefix for shortcut labels. Spelled out because the bundled fallback fonts
/// have no ⌘ glyph.
pub const CMD: &str = if cfg!(target_os = "macos") { "Cmd+" } else { "Ctrl+" };

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chinese_and_latin_share_a_baseline() {
        let mut fonts = egui::epaint::text::Fonts::new(Default::default(), font_definitions());
        if !fonts.definitions().font_data.contains_key("cjk") {
            return; // No system CJK font here.
        }
        for size in [11.0, 13.0, 20.0] {
            let galley = fonts.with_pixels_per_point(2.0).layout_no_wrap("H\u{4E2D}".into(), egui::FontId::proportional(size), Color32::WHITE);
            let [h, zh] = &galley.rows[0].glyphs[..] else { panic!() };
            let center = |g: &egui::epaint::text::Glyph| g.pos.y + g.uv_rect.offset.y + g.uv_rect.size.y / 2.0;
            // The ideograph's middle lines up with the capital's, give or take a pixel.
            assert!((center(h) - center(zh)).abs() <= 0.5, "size {size}: {} vs {}", center(h), center(zh));
        }
    }

    #[test]
    fn theme_choice_follows_the_system_only_when_asked() {
        assert!(!wants_light("dark", Some(egui::Theme::Light)));
        assert!(wants_light("light", Some(egui::Theme::Dark)));
        assert!(wants_light("system", Some(egui::Theme::Light)));
        assert!(!wants_light("system", Some(egui::Theme::Dark)));
        assert!(!wants_light("system", None));
    }
}
