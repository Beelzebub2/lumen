//! Dates, for monthly allowances and the age of an account.

/// Days since 1970 for a date (Howard Hinnant's `days_from_civil`).
fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// The calendar month of a Unix time, counted from year 0, in UTC.
pub fn month(seconds: u64) -> i64 {
    let shifted = (seconds / 86_400) as i64 + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let shifted_month = (5 * of_year + 2) / 153;
    // March is month 0 here, so January and February belong to the next year.
    (year + era * 400) * 12 + shifted_month + 2
}

/// Whole days from a time such as `2008-01-14T04:33:35Z` until `now`. None for anything else.
pub fn age_in_days(time: &str, now: u64) -> Option<u64> {
    let date = time.split_once('T')?.0;
    let mut parts = date.split('-').map(|part| part.parse::<i64>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    u64::try_from((now / 86_400) as i64 - days(year, month, day)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn months_turn_at_midnight_utc() {
        // 2026-12-31T23:59:59Z and the second after.
        assert_eq!(month(1_798_761_599), 2026 * 12 + 11);
        assert_eq!(month(1_798_761_600), 2027 * 12);
        // A leap day and the day after.
        assert_eq!(month(1_709_164_800), 2024 * 12 + 1);
        assert_eq!(month(1_709_251_200), 2024 * 12 + 2);
    }
    #[test]
    fn ages() {
        let now = 1_798_761_600;
        assert_eq!(age_in_days("2027-01-01T00:00:00Z", now), Some(0));
        assert_eq!(age_in_days("2026-12-02T23:00:00Z", now), Some(30));
        assert_eq!(age_in_days("1970-01-01T00:00:00Z", 86_400), Some(1));
        for bad in ["", "2026-12-02", "2026-13-02T0", "x-1-1T", "2026-1-1-1T", "2028-01-01T0"] {
            assert_eq!(age_in_days(bad, now), None, "{bad}");
        }
    }
}
