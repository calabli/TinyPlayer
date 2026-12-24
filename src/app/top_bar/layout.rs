use super::TITLE_BUTTON_W;

pub(super) const INSET: f32 = 12.0;
pub(super) const BACK: f32 = 78.0;
pub(super) const GAP: f32 = 6.0;
pub(super) const MORE: f32 = 30.0;
pub(super) const SWITCH_GAP: f32 = 16.0;
const MIN_TITLE: f32 = 120.0;

#[derive(Debug)]
pub(super) struct Layout {
    pub back: f32,
    pub actions: f32,
    pub title: f32,
    pub end: f32,
    pub switches: bool,
}

impl Layout {
    // All coordinates relative to the stage, excluding the window controls.
    pub fn new(width: f32, buttons: usize, show_title: bool, switches_width: f32, primary: f32) -> Self {
        let slots = buttons as f32 * TITLE_BUTTON_W;
        let back = (width - INSET - slots - MORE - 3.0 * GAP).clamp(30.0, BACK);
        let actions = INSET + back + GAP;
        let title = actions + slots + 2.0 * GAP;
        let required = if show_title { MIN_TITLE } else { 0.0 };
        let switches = width >= title + required + primary + MORE + switches_width + 4.0 * GAP;
        let end = width - MORE - GAP - if switches { switches_width + 2.0 * GAP } else { 0.0 };
        Self { back, actions, title, end, switches }
    }

    pub fn budget(&self, show_title: bool) -> f32 {
        (self.end - self.title - if show_title { MIN_TITLE + GAP } else { 0.0 }).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_stay_separate_and_move_at_most_one_point_per_step() {
        for controls in [16.0, 76.0] {
            for buttons in 0..=3 {
                for title in [true, false] {
                    for switches in [155.0, 240.0, 320.0] {
                        let mut prev: Option<f32> = None;
                        for stage in 240..=1920 {
                            let width = stage as f32 - controls;
                            let layout = Layout::new(width, buttons, title, switches, 160.0);
                            let right = layout.actions + TITLE_BUTTON_W * buttons as f32 + 3.0;
                            assert!(right <= layout.end + GAP);
                            assert!(layout.end + GAP + MORE <= width);
                            if let Some(x) = prev {
                                assert!((x - layout.actions).abs() <= 1.0);
                            }
                            prev = Some(layout.actions);
                            if stage >= 480 {
                                assert_eq!(layout.back, BACK);
                            }
                        }
                    }
                }
            }
        }
    }
}
