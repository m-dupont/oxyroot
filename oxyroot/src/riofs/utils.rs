use crate::riofs::Error;
use chrono::{DateTime, Datelike, Timelike, Utc};

pub fn decode_name_cycle(namecycle: &str) -> Result<(&str, u16), Error> {
    let toks: Vec<_> = namecycle.split(';').collect();

    match toks.len() {
        1 => Ok((toks[0], 9999)),
        2 => {
            if toks[0].is_empty() {
                return Err(Error::CantDecodeNameCycle(namecycle.to_string()));
            }
            let cycle = match toks[1] {
                "" | "*" => 9999,
                s => s
                    .parse::<u16>()
                    .map_err(|_| Error::CantDecodeNameCycle(namecycle.to_string()))?,
            };
            Ok((toks[0], cycle))
        }

        _ => Err(Error::CantDecodeNameCycle(namecycle.to_string())),
    }
}

pub(crate) fn now() -> DateTime<Utc> {
    Utc::now()
}

pub(crate) fn datetime_to_u32(datetime: DateTime<Utc>) -> u32 {
    let year = datetime.year() as u32;
    let month = datetime.month();
    let day = datetime.day();
    let hour = datetime.hour();
    let minute = datetime.minute();
    let second = datetime.second();

    if year < 1995 {
        panic!("year {} is less than 1995", year);
    }

    ((year - 1995) << 26) | (month << 22) | (day << 17) | (hour << 12) | (minute << 6) | second
}
