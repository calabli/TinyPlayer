//! The shared read and write format of persisted user settings.

use super::{HashMap, LoopMode, ResumeMode, Settings, audio_fx};

macro_rules! encode {
    ($value:expr, flag) => { if $value { "1" } else { "0" }.to_owned() };
    ($value:expr, number) => { $value.to_string() };
    ($value:expr, text) => { $value.clone() };
    ($value:expr, resume) => {
        match $value {
            ResumeMode::Auto => "auto",
            ResumeMode::Ask => "ask",
            ResumeMode::Start => "start",
        }.to_owned()
    };
    ($value:expr, repeat) => { $value.as_str().to_owned() };
    ($value:expr, gains) => { audio_fx::encode_gains(&$value) };
}

macro_rules! decode {
    ($value:expr, $default:expr, flag) => { $value.map_or($default, |v| v == "1") };
    ($value:expr, $default:expr, number) => { $value.and_then(|v| v.parse().ok()).unwrap_or($default) };
    ($value:expr, $default:expr, text) => { $value.cloned().unwrap_or($default) };
    ($value:expr, $default:expr, resume) => {
        match $value.map(String::as_str) {
            Some("ask") => ResumeMode::Ask,
            Some("start") => ResumeMode::Start,
            Some("auto") => ResumeMode::Auto,
            _ => $default,
        }
    };
    ($value:expr, $default:expr, repeat) => { $value.and_then(|v| LoopMode::parse(v)).unwrap_or($default) };
    ($value:expr, $default:expr, gains) => { $value.map_or($default, |v| audio_fx::parse_gains(v)) };
}

macro_rules! persisted {
    ($($field:ident: $kind:ident),+ $(,)?) => {
        pub(super) fn settings_pairs(s: &Settings) -> Vec<(&'static str, String)> {
            vec![$((stringify!($field), encode!(s.$field, $kind))),+]
        }

        pub(super) fn decode_settings(map: &HashMap<String, String>) -> Settings {
            let defaults = Settings::default();
            Settings {
                $($field: decode!(map.get(stringify!($field)), defaults.$field, $kind)),+,
                audio_channel: defaults.audio_channel,
            }
        }
    };
}

// Field names are the existing SQLite keys.
persisted! {
    remember: flag, resume_mode: resume, min_duration: number,
    clear_finished: flag, clear_on_exit: flag,
    fill_folder: flag, loop_mode: repeat, shuffle: flag,
    hwdec: flag, aspect: text, enhance: flag, tone_mapping: text, interpolation: flag,
    sub_auto: flag, sub_size: number, sub_pos: number, sub_lang: text, sub_font: text,
    sub_color: text, sub_outline: number, sub_shadow: flag, sub_ass_force: flag,
    audio_norm: flag, eq: gains,
    theme: text, language: text, auto_update: flag, auto_download: flag,
    frameless: flag, device_volume: flag, multi_window: flag, remember_window: flag,
    show_replays: flag, trash_days: number,
}
