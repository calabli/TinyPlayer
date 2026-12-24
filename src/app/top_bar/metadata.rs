use super::*;

/// Average over the whole file, using the same MB as the file-size badge.
fn mb_per_minute(bytes: u64, seconds: f64) -> Option<f64> {
    if bytes == 0 || !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    let rate = bytes as f64 / (1024.0 * 1024.0) * 60.0 / seconds;
    rate.is_finite().then_some(rate)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Kind {
    Size,
    Rate,
    Private,
    Resolution,
    Codec,
    Hardware,
    Plays,
}

pub(super) struct Tag {
    pub kind: Kind,
    pub text: String,
    pub hardware: bool,
}

#[derive(PartialEq)]
struct Key {
    size: Option<u64>,
    duration: u64,
    plays: i64,
    private: bool,
    english: bool,
    height: i64,
}

#[derive(Default)]
pub(in crate::app) struct Info {
    pub(super) tags: Vec<Tag>,
    pub(super) menu: Option<egui::Id>,
    key: Option<Key>,
    codec: String,
    decoder: String,
}

impl Info {
    pub(in crate::app) fn menu_open(&self, ctx: &egui::Context) -> bool {
        self.menu.is_some_and(|id| egui::Popup::is_id_open(ctx, id))
    }

    pub(super) fn refresh(&mut self, s: &crate::player::State, size: Option<u64>, plays: i64, private: bool) {
        let key = Key {
            size,
            duration: s.duration.to_bits(),
            plays,
            private,
            english: crate::i18n::is_english(),
            height: s.height,
        };
        if self.key.as_ref() == Some(&key) && self.codec == s.codec && self.decoder == s.hwdec {
            return;
        }
        self.key = Some(key);
        self.codec.clone_from(&s.codec);
        self.decoder.clone_from(&s.hwdec);
        self.tags.clear();
        let mut add = |kind, text| {
            self.tags.push(Tag { kind, text, hardware: kind == Kind::Hardware && !s.hwdec.is_empty() })
        };
        if let Some(bytes) = size.filter(|&b| b > 0) {
            add(Kind::Size, crate::recycle_page::size_text(bytes as i64));
            if let Some(value) = mb_per_minute(bytes, s.duration) {
                let amount = if value < 0.1 { "<0.1".to_owned() } else { format!("{value:.1}") };
                add(Kind::Rate, format!("{amount} {}", tr("MB/min")));
            }
        }
        if private {
            add(Kind::Private, "PRIVATE".into());
        }
        if plays > 0 && !private {
            add(Kind::Plays, format!("PLAYED {plays}×"));
        }
        if !s.codec.is_empty() {
            add(Kind::Codec, s.codec.clone());
        }
        if s.height > 0 {
            add(Kind::Resolution, format!("{}P", s.height));
        }
        add(
            Kind::Hardware,
            if s.hwdec.is_empty() { "SW".into() } else { format!("HW · {}", s.hwdec.to_uppercase()) },
        );
        self.tags.sort_by_key(|tag| tag.kind);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn average_size_uses_minutes_and_binary_megabytes() {
        assert_eq!(mb_per_minute(75 * 1024 * 1024, 90.0), Some(50.0));
        assert_eq!(mb_per_minute(0, 60.0), None);
        for seconds in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(mb_per_minute(1024, seconds), None);
        }
    }

    #[test]
    fn updates_size_duration_and_privacy_without_leaking_previous_values() {
        let mut info = Info::default();
        let mut state = crate::player::State::default();
        let mb = 1024 * 1024;
        info.refresh(&state, Some(50 * mb), 3, false);
        assert!(!info.tags.iter().any(|t| t.kind == Kind::Rate));
        state.duration = 120.0;
        info.refresh(&state, Some(50 * mb), 3, false);
        assert!(info.tags.iter().any(|t| t.text.starts_with("25.0 ")));
        info.refresh(&state, Some(100 * mb), 3, true);
        assert!(info.tags.iter().any(|t| t.text.starts_with("50.0 ")));
        assert!(!info.tags.iter().any(|t| t.kind == Kind::Plays));
        info.refresh(&state, None, 0, false);
        assert!(!info.tags.iter().any(|t| matches!(t.kind, Kind::Rate | Kind::Size | Kind::Private)));
    }
}
