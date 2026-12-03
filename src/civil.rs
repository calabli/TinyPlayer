//! Calendar dates without a time zone, for the statistics page. Today's local
//! date comes from SQLite; everything after that is plain day arithmetic.

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub struct Date {
    pub y: i32,
    pub m: u32,
    pub d: u32,
}

impl Date {
    pub fn new(y: i32, m: u32, d: u32) -> Self {
        Self { y, m, d }
    }

    /// "YYYY-MM-DD".
    pub fn parse(s: &str) -> Option<Self> {
        let mut it = s.split('-');
        let y = it.next()?.parse().ok()?;
        let m = it.next()?.parse().ok()?;
        let d = it.next()?.parse().ok()?;
        ((1..=12).contains(&m) && d >= 1 && d <= days_in_month(y, m)).then_some(Self { y, m, d })
    }

    pub fn iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.y, self.m, self.d)
    }

    /// Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    pub fn days(self) -> i64 {
        let y = i64::from(self.y) - i64::from(self.m <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let m = i64::from(self.m);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(self.d) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    pub fn from_days(z: i64) -> Self {
        let z = z + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let y = (yoe + era * 400 + i64::from(m <= 2)) as i32;
        Self { y, m, d }
    }

    pub fn add(self, n: i64) -> Self {
        Self::from_days(self.days() + n)
    }

    /// 0 = Monday … 6 = Sunday.
    pub fn weekday(self) -> u8 {
        // 1970-01-01 was a Thursday.
        ((self.days() + 3).rem_euclid(7)) as u8
    }

    pub fn monday(self) -> Self {
        self.add(-i64::from(self.weekday()))
    }

    pub fn first_of_month(self) -> Self {
        Self { d: 1, ..self }
    }

    /// The first day of the month `n` months away.
    pub fn add_months(self, n: i32) -> Self {
        let total = self.y * 12 + self.m as i32 - 1 + n;
        Self { y: total.div_euclid(12), m: total.rem_euclid(12) as u32 + 1, d: 1 }
    }

    pub fn last_of_month(self) -> Self {
        Self { d: days_in_month(self.y, self.m), ..self }
    }

    /// Days from `self` to `other`, both included.
    pub fn span(self, other: Self) -> usize {
        (other.days() - self.days() + 1).max(0) as usize
    }
}

pub fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_numbers_round_trip() {
        assert_eq!(Date::new(1970, 1, 1).days(), 0);
        assert_eq!(Date::new(2000, 3, 1).days(), 11_017);
        for z in [-800_000, -1, 0, 59, 11_016, 20_000, 20_515, 60_000] {
            assert_eq!(Date::from_days(z).days(), z);
        }
        assert_eq!(Date::new(2024, 2, 28).add(1), Date::new(2024, 2, 29));
        assert_eq!(Date::new(2023, 2, 28).add(1), Date::new(2023, 3, 1));
        assert_eq!(Date::new(2026, 12, 31).add(1), Date::new(2027, 1, 1));
    }

    #[test]
    fn weekdays_months_and_parsing() {
        assert_eq!(Date::new(2026, 12, 3).weekday(), 3); // Thursday
        assert_eq!(Date::new(2026, 12, 3).monday(), Date::new(2026, 11, 30));
        assert_eq!(Date::new(2026, 1, 15).add_months(-1), Date::new(2025, 12, 1));
        assert_eq!(Date::new(2026, 12, 15).add_months(1), Date::new(2027, 1, 1));
        assert_eq!(Date::new(2024, 2, 10).last_of_month(), Date::new(2024, 2, 29));
        assert_eq!(Date::parse("2026-12-03"), Some(Date::new(2026, 12, 3)));
        assert_eq!(Date::parse("2026-02-30"), None);
        assert_eq!(Date::new(2026, 1, 5).iso(), "2026-01-05");
        assert_eq!(Date::new(2026, 11, 4).span(Date::new(2026, 12, 3)), 30);
        assert!(Date::new(2025, 12, 31) < Date::new(2026, 1, 1));
    }
}
