//! The Statistics page of the settings window: how long and when things were
//! watched over 7 days, 30 days, all time or a custom range. The data is
//! seconds per local day and hour (see `watch_time.rs`); nothing about what
//! was played.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::civil::Date;
use crate::history::Store;
use crate::i18n::{self, tf, tr};
use crate::icons::{self, Icon};
use crate::settings_panel::{segment, text_link};
use crate::theme::{self, ACCENT};

/// The page rereads the database this often while it's open.
const REFRESH_SECS: f64 = 5.0;
const DANGER: Color32 = Color32::from_rgb(0xF8, 0x51, 0x49);
const ORANGE: Color32 = Color32::from_rgb(0xFF, 0x9F, 0x0A);
/// Up to this many days the bottom grid shows each day by hour; longer
/// ranges get one cell per day.
const HOURLY_MAX_DAYS: usize = 7;

#[derive(Clone, Copy, PartialEq, Default)]
enum Range {
    #[default]
    Week,
    Month,
    All,
    Custom(Date, Date),
}

struct Picker {
    from: Date,
    /// None while the end day is still to be picked.
    to: Option<Date>,
    month: Date,
    /// Days of `month` that have watch time, read when the month changes.
    watched: Vec<bool>,
    watched_month: Option<Date>,
    preset: Option<usize>,
}

pub struct Day {
    pub date: Date,
    pub secs: f64,
    pub hours: [f64; 24],
}

struct Loaded {
    at: f64,
    range: Range,
    today: Date,
    first: Option<Date>,
    from: Date,
    to: Date,
    days: Vec<Day>,
    /// The same number of days just before, for 7 and 30 days.
    before: f64,
}

#[derive(Default)]
pub struct StatsState {
    range: Range,
    picker: Option<Picker>,
    loaded: Option<Loaded>,
    confirm_clear_until: f64,
}

// ---- Data ----

/// One entry per day from `from` to `to`, filled from (day, hour, secs) rows.
pub fn days_between(from: Date, to: Date, rows: &[(String, usize, f64)]) -> Vec<Day> {
    let mut days: Vec<Day> = (0..from.span(to) as i64).map(|i| Day { date: from.add(i), secs: 0.0, hours: [0.0; 24] }).collect();
    for (day, hour, secs) in rows {
        let Some(d) = Date::parse(day) else { continue };
        if d < from || d > to || *hour >= 24 {
            continue;
        }
        let i = (d.days() - from.days()) as usize;
        days[i].hours[*hour] += secs;
        days[i].secs += secs;
    }
    days
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Unit {
    Day,
    Week,
    Month,
}

pub struct Bucket {
    pub from: Date,
    pub to: Date,
    pub secs: f64,
}

/// Bars for the chart: one a day up to 31 days, one a week up to about four
/// months, one a month beyond.
pub fn buckets(days: &[Day]) -> (Unit, Vec<Bucket>) {
    let unit = match days.len() {
        0..=31 => Unit::Day,
        32..=124 => Unit::Week,
        _ => Unit::Month,
    };
    let mut out: Vec<Bucket> = Vec::new();
    for d in days {
        let same = out.last().is_some_and(|b| match unit {
            Unit::Day => false,
            Unit::Week => b.from.monday() == d.date.monday(),
            Unit::Month => (b.from.y, b.from.m) == (d.date.y, d.date.m),
        });
        if same {
            let b = out.last_mut().expect("checked above");
            b.to = d.date;
            b.secs += d.secs;
        } else {
            out.push(Bucket { from: d.date, to: d.date, secs: d.secs });
        }
    }
    (unit, out)
}

/// The most days in a row with any watch time.
pub fn longest_run(days: &[Day]) -> usize {
    let (mut run, mut best) = (0, 0);
    for d in days {
        run = if d.secs > 0.0 { run + 1 } else { 0 };
        best = best.max(run);
    }
    best
}

fn load(store: &Store, range: Range, now: f64) -> Option<Loaded> {
    let today = Date::parse(&store.local_date(crate::history::now_secs())?)?;
    let first = store.first_watch_day().and_then(|d| Date::parse(&d));
    let (from, to, compare) = match range {
        Range::Week => (today.add(-6), today, true),
        Range::Month => (today.add(-29), today, true),
        Range::All => (first.unwrap_or(today).min(today), today, false),
        Range::Custom(a, b) => (a.min(today), b.min(today), false),
    };
    let n = from.span(to) as i64;
    let start = if compare { from.add(-n) } else { from };
    let rows = store.watch_rows(&start.iso(), &to.iso());
    let mut days = days_between(start, to, &rows);
    let before = if compare { days.drain(..n as usize).map(|d| d.secs).sum() } else { 0.0 };
    Some(Loaded { at: now, range, today, first, from, to, days, before })
}

// ---- Text ----

pub fn weekday_name(i: u8) -> &'static str {
    tr(["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][i as usize % 7])
}

fn month_name(m: u32) -> &'static str {
    tr(["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(m as usize + 11) % 12])
}

/// "12/3", or "2025/12/3" outside this year.
fn short_date(d: Date, today: Date) -> String {
    if d.y == today.y { format!("{}/{}", d.m, d.d) } else { format!("{}/{}/{}", d.y, d.m, d.d) }
}

fn full_date(d: Date) -> String {
    format!("{}/{}/{}", d.y, d.m, d.d)
}

fn range_text(a: Date, b: Date, today: Date) -> String {
    if a.y == today.y && b.y == today.y {
        format!("{} \u{2013} {}", short_date(a, today), short_date(b, today))
    } else {
        format!("{} \u{2013} {}", full_date(a), full_date(b))
    }
}

fn month_title(m: Date) -> String {
    if i18n::is_english() { format!("{} {}", month_name(m.m), m.y) } else { tf("{} year {} month", &[&m.y, &m.m]) }
}

pub fn watch_duration(secs: f64) -> String {
    let mins = (secs / 60.0).round() as i64;
    if secs > 0.0 && mins == 0 {
        return tr("Under a minute").to_string();
    }
    match (mins / 60, mins % 60) {
        (0, m) => tf("{} min", &[&m]),
        (h, 0) => tf("{} h", &[&h]),
        (h, m) => tf("{} h {} min", &[&h, &m]),
    }
}

fn amount(secs: f64) -> String {
    if secs > 0.0 { watch_duration(secs) } else { tr("Not watched").to_string() }
}

fn shade(v: f64, max: f64) -> Color32 {
    if v > 0.0 { ACCENT.gamma_multiply(0.15 + 0.85 * (v / max.max(1e-9)) as f32) } else { theme::tint(14) }
}

// ---- Page ----

pub fn show(ui: &mut egui::Ui, p: &egui::Painter, panel: Rect, nav_right: f32, st: &mut StatsState, store: Option<&Store>, now: f64) {
    let left = nav_right + 20.0;
    let right = panel.right() - 20.0;
    let picker_was_open = st.picker.is_some();

    // Range switch beside the title, and the chosen dates for a custom range.
    let seg_row = Rect::from_min_max(pos2(left, panel.top() + 10.0), pos2(panel.right() - 44.0, panel.top() + 38.0));
    let custom_on = matches!(st.range, Range::Custom(..)) || st.picker.is_some();
    let sel = if custom_on { 3 } else { [Range::Week, Range::Month, Range::All].iter().position(|r| *r == st.range).unwrap_or(0) };
    let labels = [tr("7 days"), tr("30 days"), tr("All"), tr("Custom")];
    let seg_w: f32 = labels.iter().map(|l| p.layout_no_wrap(l.to_string(), FontId::proportional(12.0), theme::text()).size().x + 20.0).sum::<f32>() + 6.0;
    let seg_rect = Rect::from_min_max(pos2(seg_row.right() - seg_w, seg_row.top()), seg_row.max);
    match segment(ui, p, seg_row, "watch_range", &labels, sel, true) {
        Some(3) => open_picker(st, store),
        Some(i) => {
            st.range = [Range::Week, Range::Month, Range::All][i];
            st.picker = None;
        }
        None => {}
    }
    let mut chip_rect = Rect::NOTHING;
    if let (Range::Custom(a, b), Some(l)) = (st.range, &st.loaded) {
        let text = range_text(a, b, l.today);
        let g = p.layout_no_wrap(text.clone(), FontId::proportional(12.0), theme::text());
        chip_rect = Rect::from_min_size(pos2(seg_rect.left() - 10.0 - g.size().x - 34.0, seg_row.center().y - 13.0), vec2(g.size().x + 34.0, 26.0));
        let resp = ui.interact(chip_rect, ui.scope_id().with("watch_chip"), Sense::click());
        p.rect_filled(chip_rect, 8.0, theme::panel());
        p.rect_stroke(chip_rect, 8.0, Stroke::new(if resp.hovered() { 1.0 } else { 0.5 }, if resp.hovered() { ACCENT } else { theme::line() }), StrokeKind::Inside);
        calendar_glyph(p, pos2(chip_rect.left() + 14.0, chip_rect.center().y), theme::text_2());
        p.text(pos2(chip_rect.left() + 25.0, chip_rect.center().y), Align2::LEFT_CENTER, text, FontId::proportional(12.0), theme::text());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            open_picker(st, store);
        }
    }

    let stale = st.loaded.as_ref().is_none_or(|l| l.range != st.range || now - l.at > REFRESH_SECS);
    if stale && let Some(store) = store {
        crate::watch_time::flush(store);
        st.loaded = load(store, st.range, now);
    }
    ui.ctx().request_repaint_after_secs(REFRESH_SECS as f32);

    // Footer.
    let fy = panel.bottom() - 20.0;
    p.text(pos2(left, fy), Align2::LEFT_CENTER, tr("Records how long and when, never what. Private mode isn't counted"), FontId::proportional(11.0), theme::text_3());
    let armed = now < st.confirm_clear_until;
    let label = if armed { tr("Click again to confirm") } else { tr("Clear stats") };
    if text_link(ui, p, pos2(right, fy), "clear_watch", label, if armed { DANGER } else { theme::text_2() }).clicked {
        if armed {
            if let Some(store) = store {
                store.clear_watch_time();
            }
            crate::watch_time::discard();
            st.loaded = None;
            st.confirm_clear_until = 0.0;
        } else {
            st.confirm_clear_until = now + 3.0;
        }
    }
    if armed {
        ui.ctx().request_repaint_after_secs((st.confirm_clear_until - now) as f32);
    }

    if let Some(l) = &st.loaded {
        draw_body(ui, p, l, left, right, panel.top(), fy - 16.0);
    }

    if st.picker.is_some() {
        draw_picker(ui, p, st, store, panel, right, picker_was_open, seg_rect, chip_rect);
    }
}

/// Padding inside the chart cards, and their header height.
const CARD_PAD: f32 = 12.0;
const CARD_HEADER_H: f32 = 22.0;
const TILE_H: f32 = 64.0;
/// Room for weekday names left of the grids.
const GRID_LABEL_W: f32 = 30.0;

fn calendar_glyph(p: &egui::Painter, c: egui::Pos2, color: Color32) {
    let r = Rect::from_center_size(c, vec2(11.0, 10.0));
    p.rect_stroke(r, 2.0, Stroke::new(1.2, color), StrokeKind::Inside);
    p.line_segment([pos2(r.left(), r.top() + 3.0), pos2(r.right(), r.top() + 3.0)], Stroke::new(1.2, color));
}

fn draw_body(ui: &mut egui::Ui, p: &egui::Painter, l: &Loaded, left: f32, right: f32, panel_top: f32, bottom: f32) {
    let days = &l.days;
    let n = days.len().max(1);
    let total: f64 = days.iter().map(|d| d.secs).sum();
    let watched = days.iter().filter(|d| d.secs > 0.0).count();
    let today = l.today;

    // Which days these are, under the title.
    let sub = match l.range {
        Range::Week | Range::Month => range_text(l.from, l.to, today),
        Range::All => match l.first {
            Some(f) => tf("Recording since {}, {} days", &[&full_date(f), &n]),
            None => String::new(),
        },
        Range::Custom(..) => tf("{} days in all", &[&n]),
    };
    p.text(pos2(left, panel_top + 45.0), Align2::LEFT_CENTER, sub, FontId::proportional(11.0), theme::text_3());

    let top = panel_top + 58.0;
    if total <= 0.0 {
        let c = pos2((left + right) / 2.0, (top + bottom) / 2.0);
        icons::draw(p, Icon::Chart, c - vec2(0.0, 30.0), 26.0, theme::text_3());
        p.text(c, Align2::CENTER_CENTER, tr("Nothing played in this period"), FontId::proportional(13.0), theme::text_2());
        p.text(c + vec2(0.0, 22.0), Align2::CENTER_CENTER, tr("Play something and this page shows how long and when you watch"), FontId::proportional(11.0), theme::text_3());
        return;
    }
    draw_tiles(p, l, total, watched, left, right, top);

    // ---- Heights: the bars and the bottom grid share what's left ----
    let (pad, header_h) = (CARD_PAD, CARD_HEADER_H);
    let tile_h = TILE_H;
    let hourly = days.len() <= HOURLY_MAX_DAYS;
    let y1 = top + tile_h + 10.0;
    let bars_fixed = pad * 2.0 + header_h + 18.0;
    // Bottom card without its rows: header, axis, and for the calendar the
    // month names and the hour strip.
    let grid_fixed = pad * 2.0 + header_h + 18.0 + if hourly { 0.0 } else { 14.0 + 8.0 + 10.0 };
    let (row_min, row_max) = if hourly { (9.0, 15.0) } else { (7.0, 12.0) };
    let spare = (bottom - y1 - 10.0 - bars_fixed - grid_fixed).max(0.0);
    let bars_h = (spare - row_max * 7.0).clamp(40.0, 100.0);
    let row_h = ((spare - bars_h) / 7.0).clamp(row_min, row_max);

    let bars_bottom = draw_bars(ui, p, l, left, right, y1, bars_fixed + bars_h, bars_h);

    // ---- Bottom grid ----
    let y2 = bars_bottom + 10.0;
    let rows_h = if hourly { row_h * 7.0 } else { (row_h + 2.0) * 7.0 };
    let card = Rect::from_min_max(pos2(left, y2), pos2(right, y2 + grid_fixed + rows_h));
    p.rect_filled(card, 12.0, theme::panel());
    let inner = card.shrink(pad);
    let mut hours = [0.0f64; 24];
    for d in days {
        for (h, v) in d.hours.iter().enumerate() {
            hours[h] += v;
        }
    }
    let peak = hours.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(h, _)| h);
    let grid_top = inner.top() + header_h;
    if hourly {
        draw_hour_grid(ui, p, l, inner, grid_top, row_h, peak);
    } else {
        draw_day_calendar(ui, p, l, inner, grid_top, row_h, peak, &hours);
    }
}

/// The three numbers at the top, chosen per range.
fn draw_tiles(p: &egui::Painter, l: &Loaded, total: f64, watched: usize, left: f32, right: f32, top: f32) {
    let days = &l.days;
    let today = l.today;
    let n = days.len().max(1);
    let grey = theme::text_3();
    let tiles: [(String, String, String, Color32); 3] = match l.range {
        Range::Week | Range::Month => {
            let today_secs = days.last().map_or(0.0, |d| d.secs);
            let yesterday = days.len().checked_sub(2).and_then(|i| days.get(i)).map_or(0.0, |d| d.secs);
            let (change, color) = if l.before > 0.0 {
                let pct = ((total - l.before) / l.before * 100.0).round() as i64;
                if pct >= 0 {
                    (tf("↑ {}% vs prior {} days", &[&pct, &n]), theme::switch_on())
                } else {
                    (tf("↓ {}% vs prior {} days", &[&-pct, &n]), ORANGE)
                }
            } else {
                (String::new(), grey)
            };
            [
                (tr("Today").into(), watch_duration(today_secs), tf("Yesterday {}", &[&watch_duration(yesterday)]), grey),
                (tf("Total, last {} days", &[&n]), watch_duration(total), change, color),
                (tr("Daily average").into(), watch_duration(total / n as f64), tf("Of {} days, watched on {}", &[&n, &watched]), grey),
            ]
        }
        Range::All => [
            (tr("All time").into(), watch_duration(total), tf("About {} a week", &[&watch_duration(total / n as f64 * 7.0)]), grey),
            (tr("Daily average").into(), watch_duration(total / n as f64), tr("Since the first record").into(), grey),
            (tr("Days watched").into(), tf("{} days", &[&watched]), tf("{}% of days", &[&((watched * 100 + n / 2) / n)]), grey),
        ],
        Range::Custom(..) => {
            let best = days.iter().max_by(|a, b| a.secs.total_cmp(&b.secs)).expect("total > 0");
            [
                (tr("Total").into(), watch_duration(total), tf("{} days", &[&n]), grey),
                (tr("Daily average").into(), watch_duration(total / n as f64), tf("Watched on {} days", &[&watched]), grey),
                (tr("Most in a day").into(), watch_duration(best.secs), format!("{} {}", short_date(best.date, today), weekday_name(best.date.weekday())), grey),
            ]
        }
    };
    let tile_w = (right - left - 20.0) / 3.0;
    let tile_h = TILE_H;
    for (i, (label, value, sub, color)) in tiles.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(left + i as f32 * (tile_w + 10.0), top), vec2(tile_w, tile_h));
        p.rect_filled(r, 12.0, theme::panel());
        p.text(r.min + vec2(14.0, 15.0), Align2::LEFT_CENTER, label, FontId::proportional(11.0), theme::text_3());
        p.text(r.min + vec2(14.0, 34.0), Align2::LEFT_CENTER, value, FontId::proportional(18.0), theme::text());
        p.text(r.min + vec2(14.0, 52.0), Align2::LEFT_CENTER, sub, FontId::proportional(10.5), color);
    }
}

/// Time watched per day, week or month. Returns the card's bottom edge.
#[allow(clippy::too_many_arguments)]
fn draw_bars(ui: &mut egui::Ui, p: &egui::Painter, l: &Loaded, left: f32, right: f32, y1: f32, card_h: f32, bars_h: f32) -> f32 {
    let days = &l.days;
    let today = l.today;
    let (pad, header_h) = (CARD_PAD, CARD_HEADER_H);
    let (unit, items) = buckets(days);
    let card = Rect::from_min_max(pos2(left, y1), pos2(right, y1 + card_h));
    p.rect_filled(card, 12.0, theme::panel());
    let inner = card.shrink(pad);
    let most = items.iter().map(|b| b.secs).fold(0.0, f64::max);
    let (title, most_label) = match unit {
        Unit::Day => (tr("Time watched per day"), tf("Most in a day: {}", &[&watch_duration(most)])),
        Unit::Week => (tr("Time watched per week"), tf("Most in a week: {}", &[&watch_duration(most)])),
        Unit::Month => (tr("Time watched per month"), tf("Most in a month: {}", &[&watch_duration(most)])),
    };
    p.text(inner.left_top() + vec2(0.0, 6.0), Align2::LEFT_CENTER, title, FontId::proportional(12.0), theme::text_2());
    p.text(inner.right_top() + vec2(0.0, 6.0), Align2::RIGHT_CENTER, most_label, FontId::proportional(11.0), theme::text_3());
    let base = inner.top() + header_h + bars_h;
    p.line_segment([pos2(inner.left(), base), pos2(inner.right(), base)], Stroke::new(0.5, theme::line()));
    let count = items.len();
    let gap = if count > 16 { 2.0 } else { 4.0 };
    let bar_w = ((inner.width() - gap * (count as f32 - 1.0)) / count as f32).max(1.0);
    let radius = if count > 16 { 2 } else { 4 };
    let label_every = count.div_ceil(8).max(1);
    for (i, b) in items.iter().enumerate() {
        let x = inner.left() + i as f32 * (bar_w + gap);
        let column = Rect::from_min_max(pos2(x, inner.top() + header_h), pos2(x + bar_w, base));
        let current = i == count - 1 && l.to == today;
        let resp = ui.interact(column, ui.scope_id().with(("watch_bar", i)), Sense::hover());
        if b.secs > 0.0 {
            let h = ((b.secs / most) as f32 * bars_h).max(3.0);
            let color = if current { ACCENT } else if resp.hovered() { ACCENT.gamma_multiply(0.7) } else { ACCENT.gamma_multiply(0.45) };
            p.rect_filled(Rect::from_min_max(pos2(x, base - h), pos2(x + bar_w, base)), egui::CornerRadius { nw: radius, ne: radius, sw: 0, se: 0 }, color);
        } else {
            p.rect_filled(Rect::from_min_max(pos2(x, base - 2.0), pos2(x + bar_w, base)), 0.0, theme::surface());
        }
        let label = if unit == Unit::Day && count <= 7 {
            if current { tr("Today").to_string() } else { weekday_name(b.from.weekday()).to_string() }
        } else if (count - 1 - i) % label_every == 0 {
            match unit {
                Unit::Month => month_name(b.from.m).to_string(),
                _ => short_date(b.from, today),
            }
        } else {
            String::new()
        };
        if !label.is_empty() {
            p.text(pos2(x + bar_w / 2.0, base + 11.0), Align2::CENTER_CENTER, label, FontId::proportional(11.0), if current { theme::text() } else { theme::text_3() });
        }
        let when = match unit {
            Unit::Day => format!("{} {}", short_date(b.from, today), weekday_name(b.from.weekday())),
            Unit::Week => range_text(b.from, b.to, today),
            Unit::Month => format!("{}/{}", b.from.y, b.from.m),
        };
        resp.on_hover_text(format!("{when} \u{b7} {}", amount(b.secs)));
    }
    card.bottom()
}

/// Up to a week: one row per day, one cell per hour.
fn draw_hour_grid(ui: &mut egui::Ui, p: &egui::Painter, l: &Loaded, inner: Rect, grid_top: f32, row_h: f32, peak: usize) {
    let days = &l.days;
    let today = l.today;
    let label_w = GRID_LABEL_W;
    p.text(inner.left_top() + vec2(0.0, 6.0), Align2::LEFT_CENTER, tr("When you watch"), FontId::proportional(12.0), theme::text_2());
    p.text(inner.right_top() + vec2(0.0, 6.0), Align2::RIGHT_CENTER, tf("Most often {}:00–{}:00", &[&peak, &(peak + 1)]), FontId::proportional(11.0), theme::text_3());
    let hottest = days.iter().flat_map(|d| d.hours).fold(0.0, f64::max);
    let cell_w = (inner.width() - label_w - 2.0 * 23.0) / 24.0;
    for (r, d) in days.iter().enumerate() {
        let y = grid_top + r as f32 * row_h;
        let is_today = d.date == today;
        let name = if is_today { tr("Today") } else { weekday_name(d.date.weekday()) };
        p.text(pos2(inner.left(), y + (row_h - 2.0) / 2.0), Align2::LEFT_CENTER, name, FontId::proportional(10.5), if is_today { theme::text() } else { theme::text_3() });
        for (h, v) in d.hours.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(inner.left() + label_w + h as f32 * (cell_w + 2.0), y), vec2(cell_w, row_h - 2.0));
            grid_cell(ui, p, cell, 3.0, shade(*v, hottest), ("watch_hour", r, h), format!("{} {} {}:00–{}:00 \u{b7} {}", short_date(d.date, today), weekday_name(d.date.weekday()), h, h + 1, amount(*v)));
        }
    }
    hour_axis(p, inner.left() + label_w, cell_w, grid_top + row_h * 7.0 + 7.0);
}

/// Longer ranges: a calendar with one cell per day, and one strip for the
/// time of day over the whole range.
#[allow(clippy::too_many_arguments)]
fn draw_day_calendar(ui: &mut egui::Ui, p: &egui::Painter, l: &Loaded, inner: Rect, grid_top: f32, row_h: f32, peak: usize, hours: &[f64; 24]) {
    let days = &l.days;
    let today = l.today;
    let label_w = GRID_LABEL_W;
    p.text(inner.left_top() + vec2(0.0, 6.0), Align2::LEFT_CENTER, tr("Day by day"), FontId::proportional(12.0), theme::text_2());
    p.text(inner.right_top() + vec2(0.0, 6.0), Align2::RIGHT_CENTER, tf("Longest run {} days · most often around {}:00", &[&longest_run(days), &peak]), FontId::proportional(11.0), theme::text_3());
    // Weeks across, Monday to Sunday down. Very long ranges keep the
    // most recent weeks that still fit at a readable size.
    let width = inner.width() - label_w;
    let max_weeks = (width / 5.0).floor() as i64;
    let mut start = l.from.monday();
    let mut weeks = (start.span(l.to) as i64 + 6) / 7;
    if weeks > max_weeks {
        start = start.add((weeks - max_weeks) * 7);
        weeks = max_weeks;
    }
    let col_w = width / weeks as f32;
    let cell_w = (col_w - 2.0).max(3.0);
    let months_y = grid_top + 6.0;
    let cal_top = grid_top + 14.0;
    let busiest = days.iter().map(|d| d.secs).fold(0.0, f64::max);
    let mut last_month = None;
    for w in 0..weeks {
        let x = inner.left() + label_w + w as f32 * col_w;
        // Month name over the week its first day falls in.
        if let Some(d) = (0..7).map(|i| start.add(w * 7 + i)).find(|d| *d >= l.from && *d <= l.to) {
            let starts = last_month != Some((d.y, d.m)) && (w == 0 || d.d <= 7);
            if starts && x + 24.0 <= inner.right() {
                p.text(pos2(x, months_y), Align2::LEFT_CENTER, month_name(d.m), FontId::proportional(10.5), theme::text_3());
                last_month = Some((d.y, d.m));
            }
        }
        for r in 0..7 {
            let d = start.add(w * 7 + r);
            if d < l.from || d > l.to {
                continue;
            }
            let secs = days.get((d.days() - l.from.days()) as usize).map_or(0.0, |x| x.secs);
            let cell = Rect::from_min_size(pos2(x, cal_top + r as f32 * (row_h + 2.0)), vec2(cell_w, row_h));
            let resp = grid_cell(ui, p, cell, 2.0, shade(secs, busiest), ("watch_day", w as usize, r as usize), format!("{} {} \u{b7} {}", full_date(d), weekday_name(d.weekday()), amount(secs)));
            if d == today && !resp {
                p.rect_stroke(cell, 2.0, Stroke::new(1.0, theme::text_2()), StrokeKind::Inside);
            }
        }
    }
    for r in (0..7).step_by(2) {
        p.text(pos2(inner.left(), cal_top + r as f32 * (row_h + 2.0) + row_h / 2.0), Align2::LEFT_CENTER, weekday_name(r as u8), FontId::proportional(10.5), theme::text_3());
    }
    // One strip for the time of day over the whole range.
    let strip_y = cal_top + (row_h + 2.0) * 7.0 + 8.0;
    p.text(pos2(inner.left(), strip_y + 5.0), Align2::LEFT_CENTER, tr("Hours"), FontId::proportional(10.5), theme::text_3());
    let hottest = hours.iter().copied().fold(0.0, f64::max);
    let cell_w = (inner.width() - label_w - 2.0 * 23.0) / 24.0;
    for (h, v) in hours.iter().enumerate() {
        let cell = Rect::from_min_size(pos2(inner.left() + label_w + h as f32 * (cell_w + 2.0), strip_y), vec2(cell_w, 10.0));
        let tip = if *v > 0.0 { tf("{}:00–{}:00 · {} in all", &[&h, &(h + 1), &watch_duration(*v)]) } else { format!("{}:00–{}:00 \u{b7} {}", h, h + 1, tr("Not watched")) };
        grid_cell(ui, p, cell, 3.0, shade(*v, hottest), ("watch_strip", h, 0), tip);
    }
    hour_axis(p, inner.left() + label_w, cell_w, strip_y + 18.0);
}

/// A grid square with a tooltip. Returns whether it's hovered.
fn grid_cell(ui: &mut egui::Ui, p: &egui::Painter, cell: Rect, radius: f32, color: Color32, id: (&str, usize, usize), tip: String) -> bool {
    p.rect_filled(cell, radius, color);
    let resp = ui.interact(cell, ui.scope_id().with(id), Sense::hover());
    let hovered = resp.hovered();
    if hovered {
        p.rect_stroke(cell, radius, Stroke::new(1.0, theme::text_2()), StrokeKind::Inside);
    }
    resp.on_hover_text(tip);
    hovered
}

fn hour_axis(p: &egui::Painter, left: f32, cell_w: f32, y: f32) {
    for h in [0usize, 6, 12, 18] {
        p.text(pos2(left + h as f32 * (cell_w + 2.0), y), Align2::LEFT_CENTER, format!("{h}:00"), FontId::proportional(10.5), theme::text_3());
    }
}

// ---- Custom range picker ----

fn open_picker(st: &mut StatsState, store: Option<&Store>) {
    let today = st.loaded.as_ref().map(|l| l.today).or_else(|| store.and_then(|s| s.local_date(crate::history::now_secs())).and_then(|d| Date::parse(&d)));
    let Some(today) = today else { return };
    let (from, to) = match st.range {
        Range::Custom(a, b) => (a, b),
        _ => (today.add(-13), today),
    };
    st.picker = Some(Picker { from, to: Some(to), month: to.first_of_month(), watched: Vec::new(), watched_month: None, preset: None });
}

const PRESETS: [&str; 6] = ["This week", "Last week", "This month", "Last month", "Last 90 days", "This year"];

fn preset_range(i: usize, today: Date) -> (Date, Date) {
    match i {
        0 => (today.monday(), today),
        1 => (today.monday().add(-7), today.monday().add(-1)),
        2 => (today.first_of_month(), today),
        3 => {
            let first = today.add_months(-1);
            (first, first.last_of_month())
        }
        4 => (today.add(-89), today),
        _ => (Date::new(today.y, 1, 1), today),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_picker(ui: &mut egui::Ui, p: &egui::Painter, st: &mut StatsState, store: Option<&Store>, panel: Rect, right: f32, was_open: bool, seg_rect: Rect, chip_rect: Rect) {
    let Some(today) = st.loaded.as_ref().map(|l| l.today) else { return };
    let first = st.loaded.as_ref().and_then(|l| l.first).unwrap_or(today);
    let Some(pk) = &mut st.picker else { return };

    if pk.watched_month != Some(pk.month)
        && let Some(store) = store
    {
        let rows = store.watch_rows(&pk.month.iso(), &pk.month.last_of_month().iso());
        pk.watched = days_between(pk.month, pk.month.last_of_month(), &rows).iter().map(|d| d.secs > 0.0).collect();
        pk.watched_month = Some(pk.month);
    }

    let cell = 30.0;
    let presets_w = 100.0;
    let w = presets_w + 12.0 + cell * 7.0 + 24.0;
    let h = 12.0 + 26.0 + 20.0 + cell * 6.0 + 44.0 + 8.0;
    let pop = Rect::from_min_size(pos2(right - w, panel.top() + 44.0), vec2(w, h));
    // Swallows clicks and hovers so nothing under the picker reacts.
    let _blocker = ui.interact(pop, ui.scope_id().with("watch_picker"), Sense::click());
    p.rect_filled(pop.translate(vec2(0.0, 6.0)).expand(2.0), 16.0, Color32::from_black_alpha(if theme::is_light() { 30 } else { 90 }));
    p.rect_filled(pop, 14.0, if theme::is_light() { Color32::WHITE } else { Color32::from_rgb(0x2A, 0x2A, 0x2D) });
    p.rect_stroke(pop, 14.0, Stroke::new(0.5, theme::line()), StrokeKind::Inside);

    let sep_x = picker_presets(ui, p, pk, pop, presets_w, today);

    let cal_left = sep_x + 12.0;
    let cal_right = cal_left + cell * 7.0;
    let hy = pop.top() + 12.0 + 13.0;
    picker_month_header(ui, p, pk, cal_left, cal_right, hy, first, today);
    picker_days(ui, p, pk, cal_left, hy, cell, today);

    // Footer: what's chosen, Cancel and Done.
    let fy = pop.bottom() - 24.0;
    p.line_segment([pos2(pop.left() + 12.0, fy - 20.0), pos2(pop.right() - 12.0, fy - 20.0)], Stroke::new(0.5, theme::line()));
    let chosen = match pk.to {
        Some(b) => tf("{}, {} days", &[&range_text(pk.from, b, today), &pk.from.span(b)]),
        None => tr("Now pick the last day").to_string(),
    };
    p.text(pos2(pop.left() + 18.0, fy), Align2::LEFT_CENTER, chosen, FontId::proportional(11.0), theme::text_2());
    let done = button(ui, p, pos2(pop.right() - 12.0, fy), "watch_done", tr("Done"), true, pk.to.is_some());
    let cancel = button(ui, p, pos2(done.0 - 6.0, fy), "watch_cancel", tr("Cancel"), false, true);

    let outside = was_open
        && ui.input(|i| i.pointer.any_click())
        && ui.input(|i| i.pointer.interact_pos()).is_some_and(|q| !pop.contains(q) && !seg_rect.contains(q) && !chip_rect.contains(q));
    if done.1 {
        if let Some(b) = pk.to {
            st.range = Range::Custom(pk.from, b);
        }
        st.picker = None;
    } else if cancel.1 || outside {
        st.picker = None;
    }
}

/// One-click ranges down the left. Returns the x of the line after them.
fn picker_presets(ui: &mut egui::Ui, p: &egui::Painter, pk: &mut Picker, pop: Rect, presets_w: f32, today: Date) -> f32 {
    let mut clicked_preset = None;
    for (i, name) in PRESETS.iter().enumerate() {
        let r = Rect::from_min_size(pos2(pop.left() + 10.0, pop.top() + 12.0 + i as f32 * 30.0), vec2(presets_w - 10.0, 26.0));
        let resp = ui.interact(r, ui.scope_id().with(("watch_preset", i)), Sense::click());
        let on = pk.preset == Some(i);
        if on {
            p.rect_filled(r, 7.0, ACCENT.gamma_multiply(0.18));
        } else if resp.hovered() {
            p.rect_filled(r, 7.0, theme::tint(14));
        }
        let c = if on { ACCENT } else if resp.hovered() { theme::text() } else { theme::text_2() };
        p.text(pos2(r.left() + 8.0, r.center().y), Align2::LEFT_CENTER, tr(name), FontId::proportional(12.0), c);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            clicked_preset = Some(i);
        }
    }
    let sep_x = pop.left() + presets_w + 4.0;
    p.line_segment([pos2(sep_x, pop.top() + 12.0), pos2(sep_x, pop.bottom() - 52.0)], Stroke::new(0.5, theme::line()));
    if let Some(i) = clicked_preset {
        let (a, b) = preset_range(i, today);
        pk.from = a;
        pk.to = Some(b);
        pk.month = b.first_of_month();
        pk.preset = Some(i);
    }
    sep_x
}

/// The month name, with arrows limited to months that have records.
#[allow(clippy::too_many_arguments)]
fn picker_month_header(ui: &mut egui::Ui, p: &egui::Painter, pk: &mut Picker, cal_left: f32, cal_right: f32, hy: f32, first: Date, today: Date) {
    p.text(pos2((cal_left + cal_right) / 2.0, hy), Align2::CENTER_CENTER, month_title(pk.month), FontId::proportional(13.0), theme::text());
    let can_back = pk.month > first.first_of_month();
    let can_forward = pk.month < today.first_of_month();
    for (forward, x, enabled) in [(false, cal_left + 12.0, can_back), (true, cal_right - 12.0, can_forward)] {
        let r = Rect::from_center_size(pos2(x, hy), vec2(24.0, 24.0));
        let resp = ui.interact(r, ui.scope_id().with(("watch_month", forward)), Sense::click());
        if enabled && resp.hovered() {
            p.rect_filled(r, 6.0, theme::tint(14));
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let c = if enabled { theme::text_2() } else { theme::text_3().gamma_multiply(0.5) };
        let dx = if forward { 2.5 } else { -2.5 };
        p.line_segment([r.center() + vec2(-dx, -5.0), r.center() + vec2(dx, 0.0)], Stroke::new(1.4, c));
        p.line_segment([r.center() + vec2(dx, 0.0), r.center() + vec2(-dx, 5.0)], Stroke::new(1.4, c));
        if enabled && resp.clicked() {
            pk.month = pk.month.add_months(if forward { 1 } else { -1 });
        }
    }
}

/// Weekday names and the days of the month. A first click starts a range,
/// a second ends it.
fn picker_days(ui: &mut egui::Ui, p: &egui::Painter, pk: &mut Picker, cal_left: f32, hy: f32, cell: f32, today: Date) {
    let wd_y = hy + 24.0;
    for i in 0..7u8 {
        p.text(pos2(cal_left + (i as f32 + 0.5) * cell, wd_y), Align2::CENTER_CENTER, weekday_name(i), FontId::proportional(10.5), theme::text_3());
    }
    let grid_top = wd_y + 12.0;
    let lead = pk.month.weekday() as usize;
    let count = crate::civil::days_in_month(pk.month.y, pk.month.m) as usize;
    let mut clicked_day = None;
    for i in 0..count {
        let d = Date::new(pk.month.y, pk.month.m, i as u32 + 1);
        let slot = lead + i;
        let r = Rect::from_min_size(pos2(cal_left + (slot % 7) as f32 * cell, grid_top + (slot / 7) as f32 * cell), vec2(cell, cell - 2.0));
        let future = d > today;
        let resp = ui.interact(r, ui.scope_id().with(("watch_day_pick", i)), if future { Sense::hover() } else { Sense::click() });
        let (a, b) = (pk.from, pk.to.unwrap_or(pk.from));
        let inside = pk.to.is_some() && d > a && d < b;
        let band = ACCENT.gamma_multiply(0.16);
        if inside {
            p.rect_filled(r, 0.0, band);
        } else if pk.to.is_some() && a != b && d == a {
            p.rect_filled(Rect::from_min_max(pos2(r.center().x, r.top()), r.max), 0.0, band);
        } else if pk.to.is_some() && a != b && d == b {
            p.rect_filled(Rect::from_min_max(r.min, pos2(r.center().x, r.bottom())), 0.0, band);
        }
        let dot = Rect::from_center_size(r.center(), vec2(26.0, 26.0));
        let edge = d == a || (pk.to.is_some() && d == b);
        if edge {
            p.rect_filled(dot, 13.0, ACCENT);
        } else if !future && resp.hovered() {
            p.rect_filled(dot, 13.0, theme::tint(18));
        }
        if d == today && !edge {
            p.rect_stroke(dot, 13.0, Stroke::new(1.0, theme::text_3()), StrokeKind::Inside);
        }
        let c = if edge { Color32::WHITE } else if future { theme::text_3() } else { theme::text() };
        p.text(dot.center(), Align2::CENTER_CENTER, format!("{}", i + 1), FontId::proportional(12.0), c);
        if !future && !edge && pk.watched.get(i).copied().unwrap_or(false) {
            p.circle_filled(pos2(r.center().x, dot.bottom() - 3.0), 1.5, ACCENT.gamma_multiply(0.8));
        }
        if !future && resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            clicked_day = Some(d);
        }
    }
    if let Some(d) = clicked_day {
        pk.preset = None;
        match pk.to {
            // A full range is set: start a new one.
            Some(_) => {
                pk.from = d;
                pk.to = None;
            }
            None if d < pk.from => {
                pk.to = Some(pk.from);
                pk.from = d;
            }
            None => pk.to = Some(d),
        }
    }
}

/// A small text button ending at `right_center`. Returns (left edge, clicked).
fn button(ui: &mut egui::Ui, p: &egui::Painter, right_center: egui::Pos2, id: &str, text: &str, primary: bool, enabled: bool) -> (f32, bool) {
    let font = FontId::proportional(12.0);
    let tw = p.layout_no_wrap(text.to_string(), font.clone(), theme::text()).size().x;
    let r = Rect::from_min_max(pos2(right_center.x - tw - 28.0, right_center.y - 13.0), pos2(right_center.x, right_center.y + 13.0));
    let resp = ui.interact(r, ui.scope_id().with(id), if enabled { Sense::click() } else { Sense::hover() });
    let a = if enabled { 1.0 } else { 0.4 };
    if primary {
        let bg = if enabled && resp.hovered() { ACCENT.lerp_to_gamma(Color32::WHITE, 0.12) } else { ACCENT };
        p.rect_filled(r, 7.0, bg.gamma_multiply(a));
    } else if resp.hovered() {
        p.rect_filled(r, 7.0, theme::tint(14));
    }
    let c = if primary { Color32::WHITE } else { theme::text_2() };
    p.text(r.center(), Align2::CENTER_CENTER, text, font, c.gamma_multiply(a));
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    (r.left(), enabled && resp.clicked())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> Date {
        Date::new(y, m, day)
    }

    #[test]
    fn days_fill_from_rows_inside_the_range() {
        let rows = vec![
            ("2026-12-01".to_string(), 20, 600.0),
            ("2026-12-01".to_string(), 21, 300.0),
            ("2026-12-03".to_string(), 9, 60.0),
            ("2026-11-01".to_string(), 9, 999.0), // outside
        ];
        let days = days_between(d(2026, 11, 30), d(2026, 12, 3), &rows);
        assert_eq!(days.len(), 4);
        assert_eq!(days[0].date, d(2026, 11, 30));
        assert_eq!(days[1].secs, 900.0);
        assert_eq!(days[1].hours[20], 600.0);
        assert_eq!(days[2].secs, 0.0);
        assert_eq!(days[3].hours[9], 60.0);
    }

    #[test]
    fn bars_merge_into_weeks_and_months_as_the_range_grows() {
        let span = |n: i64| days_between(d(2026, 1, 1), d(2026, 1, 1).add(n - 1), &[]);
        assert_eq!(buckets(&span(30)).0, Unit::Day);
        assert_eq!(buckets(&span(30)).1.len(), 30);

        let (unit, weeks) = buckets(&span(60));
        assert_eq!(unit, Unit::Week);
        // 2026-01-01 is a Thursday: a short first week, then whole ones.
        assert_eq!(weeks[0].from, d(2026, 1, 1));
        assert_eq!(weeks[0].to, d(2026, 1, 4));
        assert!(weeks[1..weeks.len() - 1].iter().all(|w| w.from.weekday() == 0 && w.from.span(w.to) == 7));

        let (unit, months) = buckets(&span(300));
        assert_eq!(unit, Unit::Month);
        assert_eq!(months.len(), 10);
        assert_eq!(months[1].from, d(2026, 2, 1));
        assert_eq!(months[1].to, d(2026, 2, 28));
    }

    #[test]
    fn longest_run_counts_consecutive_days() {
        let mut days = days_between(d(2026, 1, 1), d(2026, 1, 10), &[]);
        for i in [0, 2, 3, 4, 7, 8] {
            days[i].secs = 1.0;
        }
        assert_eq!(longest_run(&days), 3);
    }

    #[test]
    fn presets_cover_the_expected_days() {
        let today = d(2026, 12, 3); // Thursday
        assert_eq!(preset_range(0, today), (d(2026, 11, 30), today));
        assert_eq!(preset_range(1, today), (d(2026, 11, 23), d(2026, 11, 29)));
        assert_eq!(preset_range(2, today), (d(2026, 12, 1), today));
        assert_eq!(preset_range(3, today), (d(2026, 11, 1), d(2026, 11, 30)));
        assert_eq!(preset_range(4, today).0.span(today), 90);
        assert_eq!(preset_range(5, today), (d(2026, 1, 1), today));
    }

    #[test]
    fn dates_read_short_within_this_year() {
        let today = d(2026, 12, 3);
        assert_eq!(short_date(d(2026, 1, 20), today), "1/20");
        assert_eq!(range_text(d(2026, 11, 1), d(2026, 11, 30), today), "11/1 \u{2013} 11/30");
        assert_eq!(range_text(d(2025, 12, 20), d(2026, 1, 3), today), "2025/12/20 \u{2013} 2026/1/3");
        assert_eq!(watch_duration(5040.0), tf("{} h {} min", &[&1, &24]));
        assert_eq!(watch_duration(20.0), tr("Under a minute"));
    }
}
