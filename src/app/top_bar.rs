//! Single-player controls stay anchored while title and metadata flex.
use super::*;
mod layout;
mod metadata;
use layout::*;
pub(super) use metadata::Info;

/// Fixed-width action slots next to the library button.
const TITLE_BUTTON_W: f32 = 26.0;

/// Folder button after the title: shows the playing file in Finder or
/// Explorer (local files only).
fn folder_button(ui: &mut egui::Ui, stage: Rect, left: f32, alpha: f32) -> bool {
    let r =
        Rect::from_center_size(pos2(left + 16.0, stage.top() + TOP_BAR_Y), vec2(TITLE_BUTTON_W, TITLE_BUTTON_W));
    let resp = ui.interact(r, ui.scope_id().with("player_reveal"), Sense::click());
    let c = if resp.hovered() { ACCENT } else { TEXT_2 };
    icons::draw(ui.painter(), Icon::Folder, r.center(), 10.0, c.gamma_multiply(alpha));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(tf("Show in folder ({}E)", &[&theme::CMD])).clicked()
}

/// Moves the playing file into the recycle bin (local files only).
fn bin_button(ui: &mut egui::Ui, stage: Rect, left: f32, alpha: f32) -> bool {
    let r =
        Rect::from_center_size(pos2(left + 16.0, stage.top() + TOP_BAR_Y), vec2(TITLE_BUTTON_W, TITLE_BUTTON_W));
    let resp = ui.interact(r, ui.scope_id().with("player_bin"), Sense::click());
    let red = Color32::from_rgb(0xFF, 0x45, 0x3A);
    if resp.hovered() {
        ui.painter().circle_filled(r.center(), 13.0, red.gamma_multiply(0.16 * alpha));
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let c = if resp.hovered() { red } else { TEXT_2 };
    icons::draw(ui.painter(), Icon::Trash, r.center(), 13.0, c.gamma_multiply(alpha));
    let key = if cfg!(target_os = "macos") { "⌘⌫" } else { "Delete" };
    resp.on_hover_text(tf("Move to the recycle bin ({})", &[&key])).clicked()
}

/// Star beside the library button (only for files in the library).
fn fav_button(ui: &mut egui::Ui, stage: Rect, left: f32, fav: bool, alpha: f32) -> bool {
    let r =
        Rect::from_center_size(pos2(left + 16.0, stage.top() + TOP_BAR_Y), vec2(TITLE_BUTTON_W, TITLE_BUTTON_W));
    let resp = ui.interact(r, ui.scope_id().with("player_fav"), Sense::click());
    let gold = Color32::from_rgb(0xFF, 0xD6, 0x0A);
    let c = if fav {
        gold
    } else if resp.hovered() {
        Color32::WHITE
    } else {
        TEXT_2
    };
    icons::draw(
        ui.painter(),
        if fav { Icon::StarFilled } else { Icon::Star },
        r.center(),
        15.0,
        c.gamma_multiply(alpha),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.on_hover_text(if fav { tr("Unfavorite (Ctrl+D)") } else { tr("Favorite (Ctrl+D)") }).clicked()
}

/// "‹ Library" floating glass pill at the top-left of the player.
fn back_button(ui: &mut egui::Ui, stage: Rect, alpha: f32, width: f32) -> bool {
    let r = Rect::from_center_size(
        pos2(stage.left() + INSET + width / 2.0, stage.top() + TOP_BAR_Y),
        vec2(width, 28.0),
    );
    let resp = ui.interact(r, ui.scope_id().with("back_to_library"), Sense::click());
    let p = ui.painter();
    let hovered = resp.hovered();
    let c = Color32::WHITE;
    p.rect_filled(
        r,
        14.0,
        if hovered {
            Color32::from_white_alpha((44.0 * alpha) as u8)
        } else {
            theme::glass((165.0 * alpha) as u8)
        },
    );
    p.rect_stroke(
        r,
        14.0,
        Stroke::new(0.5, Color32::from_white_alpha(((if hovered { 64.0 } else { 40.0 }) * alpha) as u8)),
        StrokeKind::Inside,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let cy = r.center().y;
    let x = r.left() + 15.0;
    let st = Stroke::new(1.6, c.gamma_multiply(alpha));
    p.line_segment([pos2(x + 3.5, cy - 5.0), pos2(x - 1.5, cy)], st);
    p.line_segment([pos2(x - 1.5, cy), pos2(x + 3.5, cy + 5.0)], st);
    if width == BACK {
        p.text(
            pos2(x + 11.0, cy),
            Align2::LEFT_CENTER,
            tr("Library"),
            FontId::proportional(12.5),
            c.gamma_multiply(alpha),
        );
    }
    resp.clicked()
}

/// Everything in the player's top bar (back button, title, tags, the
/// multi-view switch) is centered on this line below the stage's top.
const TOP_BAR_Y: f32 = 24.0;

#[derive(Default)]
struct Toggles {
    multi: bool,
    windows: bool,
}

fn details(
    ui: &mut egui::Ui,
    info: &mut Info,
    title: &str,
    right: egui::Pos2,
    alpha: f32,
    compact: bool,
    several: bool,
) -> Toggles {
    let mut toggles = Toggles::default();
    let r = Rect::from_center_size(right - vec2(MORE / 2.0, 0.0), vec2(MORE, 26.0));
    let resp = ui
        .interact(r, ui.scope_id().with("video_details"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    p.rect_filled(r, 13.0, theme::glass((if resp.hovered() { 210.0 } else { 152.0 } * alpha) as u8));
    for dx in [-5.0, 0.0, 5.0] {
        p.circle_filled(r.center() + vec2(dx, 0.0), 1.35, TEXT.gamma_multiply(alpha));
    }
    let summary = |ui: &mut egui::Ui| {
        ui.set_max_width(310.0);
        ui.strong(title);
        ui.label(info.tags.iter().map(|tag| tag.text.as_str()).collect::<Vec<_>>().join("  ·  "));
    };
    let popup = egui::Popup::menu(&resp).show(|ui| {
        summary(ui);
        if compact {
            ui.separator();
            if ui.button(tr("Multi-view")).clicked() {
                toggles.multi = true;
                ui.close();
            }
            let mut enabled = several;
            if ui.checkbox(&mut enabled, tr("Several windows")).changed() {
                toggles.windows = true;
                ui.close();
            }
        }
    });
    let id = egui::Popup::default_response_id(&resp);
    if popup.is_none() {
        resp.on_hover_ui(summary);
    }
    info.menu = popup.map(|_| id);
    toggles
}

const BADGE_PAD: f32 = 8.0;
const DOT_WIDTH: f32 = 10.0;
const BADGE_FONT: f32 = 10.5;
const PRIMARY_RESERVE: f32 = 154.0;

struct Badge {
    galley: std::sync::Arc<egui::Galley>,
    width: f32,
    dot: bool,
    primary: bool,
}

fn measure_badges(p: &egui::Painter, info: &Info) -> Vec<Badge> {
    info.tags
        .iter()
        .map(|tag| {
            let galley =
                p.layout_no_wrap(tag.text.clone(), FontId::proportional(BADGE_FONT), Color32::PLACEHOLDER);
            let width = galley.size().x + 2.0 * BADGE_PAD + if tag.hardware { DOT_WIDTH } else { 0.0 };
            let primary = matches!(tag.kind, metadata::Kind::Size | metadata::Kind::Rate);
            Badge { galley, width, dot: tag.hardware, primary }
        })
        .collect()
}

fn primary_width(badges: &[Badge]) -> f32 {
    // Leave space while the asynchronous file-size request is pending.
    badges.iter().filter(|b| b.primary).map(|b| b.width + GAP).sum::<f32>().max(PRIMARY_RESERVE)
}

fn fit_badges(p: &egui::Painter, badges: &mut Vec<Badge>, mut budget: f32) {
    badges.retain_mut(|badge| {
        if badge.width > budget && badge.dot {
            badge.galley = p.layout_no_wrap("HW".into(), FontId::proportional(BADGE_FONT), Color32::PLACEHOLDER);
            badge.width = badge.galley.size().x + 2.0 * BADGE_PAD + DOT_WIDTH;
        }
        if badge.width > budget {
            return false;
        }
        budget -= badge.width + GAP;
        true
    });
}

fn draw_metadata(
    p: &egui::Painter,
    stage: Rect,
    layout: &Layout,
    visible: Vec<Badge>,
    title: Option<&str>,
    alpha: f32,
) {
    let y = stage.top() + TOP_BAR_Y;
    let mut x = stage.left() + layout.end;
    for Badge { galley: g, width, dot, .. } in visible.into_iter().rev() {
        let r = Rect::from_min_size(pos2(x - width, y - 10.5), vec2(width, 21.0));
        p.rect_filled(r, 10.5, theme::glass((152.0 * alpha) as u8));
        p.rect_stroke(
            r,
            10.5,
            Stroke::new(0.5, Color32::from_white_alpha((38.0 * alpha) as u8)),
            StrokeKind::Inside,
        );
        if dot {
            p.circle_filled(
                pos2(r.left() + 10.0, y),
                2.8,
                Color32::from_rgb(0x30, 0xD1, 0x58).gamma_multiply(alpha),
            );
        }
        p.galley(
            pos2(x - BADGE_PAD - g.size().x, y - g.size().y / 2.0),
            g,
            Color32::from_white_alpha(205).gamma_multiply(alpha),
        );
        x = r.left() - GAP;
    }
    let start = stage.left() + layout.title;
    if let Some(title) = title
        && x - start >= 32.0
    {
        let font = FontId::proportional(13.0);
        let text = elide(p, title, font.clone(), x - start);
        p.text(pos2(start, y), Align2::LEFT_CENTER, text, font, Color32::WHITE.gamma_multiply(alpha));
    }
}

impl App {
    pub(super) fn draw_player_top_bar(
        &mut self,
        ui: &mut egui::Ui,
        p: &egui::Painter,
        s: &crate::player::State,
        stage: Rect,
        alpha: f32,
        frameless: bool,
    ) {
        let ctx = ui.ctx().clone();
        let band = Rect::from_min_size(stage.min, vec2(stage.width(), 64.0));
        theme::vertical_gradient(p, band, theme::scrim((140.0 * alpha) as u8), Color32::TRANSPARENT);
        let local = crate::library_ui::is_local_file(&s.path);
        let buttons = usize::from(self.now.fav.is_some()) + 2 * usize::from(local);
        let show_title = frameless || ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
        let width = stage.width() - if frameless { WINDOW_CONTROLS_W } else { 16.0 };
        let multi = tr("Multi-view");
        let windows = tr("Several windows");
        let switches = multiview::switch_width(p, multi) + multiview::switch_width(p, windows) + SWITCH_GAP;
        let private = self.tracker.incognito;
        let plays = if private { 0 } else { self.tracker.current_play_count() };
        let size = self.side.metadata.size(&ctx, &s.path);
        self.now.top_bar.refresh(s, size, plays, private);
        let mut badges = measure_badges(p, &self.now.top_bar);
        let layout = Layout::new(width, buttons, show_title, switches, primary_width(&badges));
        fit_badges(p, &mut badges, layout.budget(show_title));
        draw_metadata(p, stage, &layout, badges, show_title.then_some(&s.title), alpha);

        let mut right = pos2(stage.left() + width, stage.top() + TOP_BAR_Y);
        let several = self.tracker.settings.multi_window;
        let mut toggle = Toggles::default();
        if layout.switches {
            let (left, flip) = multiview::switch(ui, right, "multi_toggle", false, multi, alpha, TEXT);
            toggle.multi = flip;
            right.x = left - SWITCH_GAP;
            let (left, flip) = multiview::switch(ui, right, "multi_window_toggle", several, windows, alpha, TEXT);
            toggle.windows = flip;
            right.x = left - 2.0 * GAP;
        }
        let menu = details(ui, &mut self.now.top_bar, &s.title, right, alpha, !layout.switches, several);
        if toggle.multi || menu.multi {
            self.multi.enable();
            self.show_osd(&ctx, tr("Multi-view on: click an empty slot to add a video"));
        }
        if toggle.windows || menu.windows {
            self.tracker.settings.multi_window = !several;
            self.tracker.save_settings();
            self.show_osd(
                &ctx,
                if several {
                    tr("Several windows off: videos open in this window")
                } else {
                    tr("Several windows on: opening a video starts another window (Ctrl/⌘+N for an empty one)")
                },
            );
        }
        let mut x = stage.left() + layout.actions;
        if let Some(fav) = self.now.fav {
            if fav_button(ui, stage, x, fav, alpha) {
                self.toggle_favorite(&ctx);
            }
            x += TITLE_BUTTON_W;
        }
        if local && folder_button(ui, stage, x, alpha) {
            self.show_osd(&ctx, crate::library_ui::reveal_playing(&s.path));
        }
        if local && bin_button(ui, stage, x + TITLE_BUTTON_W, alpha) {
            self.bin_playing(&ctx);
        }
        if back_button(ui, stage, alpha, layout.back) {
            if let Some(p) = &self.player {
                p.stop();
            }
            self.open_library();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_font_measurements_respect_button_and_title_space() {
        let ctx = egui::Context::default();
        theme::apply(&ctx, false);
        let mut output = ctx.run_ui(Default::default(), |ui| {
            let p = ui.painter();
            let state = crate::player::State {
                codec: "H264".into(),
                height: 1080,
                hwdec: "videotoolbox".into(),
                duration: 3600.,
                title: "Example_video_filename_1080p.mp4".into(),
                ..Default::default()
            };
            let mut info = Info::default();
            info.refresh(&state, Some(1610612736), 1, false);
            for english in [true, false] {
                let (multi, windows, unit) = if english {
                    ("Multi-view", "Several windows", "MB/min")
                } else {
                    ("\u{591a}\u{5c4f}", "\u{591a}\u{5f00}\u{7a97}\u{53e3}", "MB/\u{5206}\u{949f}")
                };
                let switches =
                    multiview::switch_width(p, multi) + multiview::switch_width(p, windows) + SWITCH_GAP;
                let rate = format!("25.6 {unit}");
                info.tags.iter_mut().find(|t| t.kind == metadata::Kind::Rate).unwrap().text = rate.clone();
                for width in [240., 320., 480., 640., 800., 854., 928., 929., 960., 1024., 1920.] {
                    for frameless in [true, false] {
                        let available = width - if frameless { WINDOW_CONTROLS_W } else { 16. };
                        let mut badges = measure_badges(p, &info);
                        let layout = Layout::new(available, 3, frameless, switches, primary_width(&badges));
                        let budget = layout.budget(frameless);
                        fit_badges(p, &mut badges, budget);
                        let used = badges.iter().map(|b| b.width + GAP).sum::<f32>() - GAP;
                        assert!(used <= budget);
                        if width >= 854. {
                            assert!(badges.iter().any(|b| b.galley.text() == rate));
                            assert!(badges.iter().any(|b| b.galley.text() == "1.50 GB"));
                            assert!(layout.switches);
                        }
                        let stage = Rect::from_min_size(pos2(0., 0.), vec2(width, 480.));
                        draw_metadata(p, stage, &layout, badges, frameless.then_some(&state.title), 1.);
                    }
                }
            }
        });
        output.textures_delta.clear();
    }
}
