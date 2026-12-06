// SPDX-License-Identifier: AGPL-3.0-or-later
//! Calendar ranges ("today", "this week") in the user's local time.

const DAY: i64 = 86_400;

/// The moment a query runs, passed in so date limits are testable.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    /// Seconds since 1970, UTC.
    pub now: i64,
    /// Local time minus UTC, in seconds.
    pub utc_offset: i32,
}

/// Days since 1970 for a calendar date (proleptic Gregorian).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

fn clamp(seconds: i64) -> u32 {
    seconds.clamp(0, u32::MAX as i64) as u32
}

/// `(from, before)` in UTC seconds for a named range; `before` is open-ended when `None`.
pub fn range_for(name: &str, clock: Clock) -> Option<(u32, Option<u32>)> {
    let offset = clock.utc_offset as i64;
    let today = (clock.now + offset).div_euclid(DAY);
    let to_utc = |local_day: i64| clamp(local_day * DAY - offset);
    let (year, month, _) = civil_from_days(today);
    Some(match name.to_ascii_lowercase().as_str() {
        "today" => (to_utc(today), None),
        "yesterday" => (to_utc(today - 1), Some(to_utc(today))),
        // 1 January 1970 was a Thursday; the week starts on Monday.
        "thisweek" => (to_utc(today - (today + 3).rem_euclid(7)), None),
        "thismonth" => (to_utc(days_from_civil(year, month, 1)), None),
        "thisyear" => (to_utc(days_from_civil(year, 1, 1)), None),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monday 7 December 2026, 10:00 in India (UTC+5:30).
    const INDIA: Clock = Clock {
        now: 1_796_617_800,
        utc_offset: 19_800,
    };

    fn local(year: i64, month: i64, day: i64) -> u32 {
        (days_from_civil(year, month, day) * DAY - 19_800) as u32
    }

    #[test]
    fn calendar_round_trips_across_leap_years() {
        for days in [-1, 0, 59, 60, 11_016, 20_794, 47_540] {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
        assert_eq!(civil_from_days(20_794), (2026, 12, 7));
    }

    #[test]
    fn today_starts_at_local_midnight_not_utc_midnight() {
        assert_eq!(range_for("today", INDIA), Some((local(2026, 12, 7), None)));
    }

    #[test]
    fn yesterday_is_one_closed_day() {
        let expected = (local(2026, 12, 6), Some(local(2026, 12, 7)));
        assert_eq!(range_for("yesterday", INDIA), Some(expected));
    }

    #[test]
    fn week_starts_on_monday() {
        assert_eq!(range_for("thisweek", INDIA).unwrap().0, local(2026, 12, 7));
        let sunday = Clock {
            now: INDIA.now - DAY,
            ..INDIA
        };
        assert_eq!(
            range_for("thisweek", sunday).unwrap().0,
            local(2026, 11, 30)
        );
    }

    #[test]
    fn month_and_year_start_on_their_first_day() {
        assert_eq!(range_for("ThisMonth", INDIA).unwrap().0, local(2026, 12, 1));
        assert_eq!(range_for("thisyear", INDIA).unwrap().0, local(2026, 1, 1));
    }

    #[test]
    fn unknown_range_is_refused() {
        assert_eq!(range_for("lastdecade", INDIA), None);
    }
}
