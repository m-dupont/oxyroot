use crate::riofs::Error;
use chrono::{DateTime, Datelike, Timelike, Utc};

pub(crate) fn decode_name_cycle(namecycle: &str) -> Result<(&str, u16), Error> {
    let toks: Vec<_> = namecycle.split(';').collect();

    match toks.len() {
        1 => Ok((toks[0], 9999)),
        2 => {
            if toks[0].is_empty() {
                return Err(Error::InvalidName(format!(
                    "cannot decode namecycle: {namecycle}"
                )));
            }
            let cycle = match toks[1] {
                "" | "*" => 9999,
                s => s.parse::<u16>().map_err(|_| {
                    Error::InvalidName(format!("cannot decode namecycle: {namecycle}"))
                })?,
            };
            Ok((toks[0], cycle))
        }

        _ => Err(Error::InvalidName(format!(
            "cannot decode namecycle: {namecycle}"
        ))),
    }
}

pub(crate) fn now() -> DateTime<Utc> {
    Utc::now()
}

pub(crate) fn datetime_to_u32(datetime: DateTime<Utc>) -> u32 {
    // Dates before the ROOT epoch (1995) are clamped to the ROOT minimum
    // `TDatime` encoding: year offset 0 (1995) with month/day/time zeroed,
    // i.e. `(1 << 22) | (1 << 17)` = 1995-01-01 00:00:00.
    if datetime.year() < 1995 {
        return (1 << 22) | (1 << 17);
    }

    let year = datetime.year() as u32;
    let month = datetime.month();
    let day = datetime.day();
    let hour = datetime.hour();
    let minute = datetime.minute();
    let second = datetime.second();

    ((year - 1995) << 26) | (month << 22) | (day << 17) | (hour << 12) | (minute << 6) | second
}

#[cfg(test)]
mod tests {
    use super::datetime_to_u32;
    use chrono::{TimeZone, Utc};

    /// A date strictly before the ROOT epoch (1995) must clamp to ROOT's
    /// minimum `TDatime` encoding (1995-01-01 00:00:00 = `(1 << 22) | (1 << 17)`)
    /// instead of panicking.
    #[test]
    fn datetime_to_u32_clamps_pre_epoch() {
        // Unix epoch: before 1995
        let dt = Utc.timestamp_opt(0, 0).single().unwrap();
        assert_eq!(datetime_to_u32(dt), (1u32 << 22) | (1u32 << 17));

        // An arbitrary pre-1995 date: also clamped.
        let dt = Utc.with_ymd_and_hms(1970, 6, 15, 12, 30, 45).unwrap();
        assert_eq!(datetime_to_u32(dt), (1u32 << 22) | (1u32 << 17));
    }

    /// The epoch date itself and post-epoch dates encode without clamping.
    #[test]
    fn datetime_to_u32_epoch_and_after() {
        // 1995-01-01 00:00:00 == the ROOT minimum encoding.
        let dt = Utc.with_ymd_and_hms(1995, 1, 1, 0, 0, 0).unwrap();
        assert_eq!(datetime_to_u32(dt), (1u32 << 22) | (1u32 << 17));

        // 1996-03-02 04:05:06: year offset 1, month 3, day 2, ...
        let dt = Utc.with_ymd_and_hms(1996, 3, 2, 4, 5, 6).unwrap();
        let expected = (1u32 << 26) | (3 << 22) | (2 << 17) | (4 << 12) | (5 << 6) | 6;
        assert_eq!(datetime_to_u32(dt), expected);
    }
}
