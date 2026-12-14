//! Position from NMEA sentences (RMC, GGA, GLL), as maptorium-gps-gate sends them.

/// Decimal degrees, north and east positive; `course` in degrees true when sent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    pub lat: f64,
    pub lng: f64,
    pub course: Option<f64>,
}

/// The position in a checksum-valid sentence with a valid fix, else `None`.
pub fn parse(line: &str) -> Option<Position> {
    let body = checked_body(line.trim())?;
    let f: Vec<&str> = body.split(',').collect();
    match f[0].get(2..)? {
        "RMC" if f.len() >= 9 && f[2] == "A" => Some(Position {
            lat: coordinate(f[3], f[4])?,
            lng: coordinate(f[5], f[6])?,
            course: f[8].parse().ok(),
        }),
        "GGA" if f.len() >= 7 && f[6].parse::<u8>().is_ok_and(|q| q > 0) => Some(Position {
            lat: coordinate(f[2], f[3])?,
            lng: coordinate(f[4], f[5])?,
            course: None,
        }),
        "GLL" if f.len() >= 7 && f[6] == "A" => Some(Position {
            lat: coordinate(f[1], f[2])?,
            lng: coordinate(f[3], f[4])?,
            course: None,
        }),
        _ => None,
    }
}

/// The text between `$` and `*HH` when the XOR checksum matches.
fn checked_body(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('$')?;
    let (body, hex) = rest.rsplit_once('*')?;
    let expected = u8::from_str_radix(hex, 16).ok()?;
    let actual = body.bytes().fold(0u8, |acc, b| acc ^ b);
    (expected == actual).then_some(body)
}

/// `ddmm.mmmm` / `dddmm.mmmm` plus hemisphere into signed decimal degrees.
fn coordinate(value: &str, hemisphere: &str) -> Option<f64> {
    let dot = value.find('.').unwrap_or(value.len());
    if dot < 3 {
        return None;
    }
    let degrees: f64 = value[..dot - 2].parse().ok()?;
    let minutes: f64 = value[dot - 2..].parse().ok()?;
    let magnitude = degrees + minutes / 60.0;
    match hemisphere {
        "N" | "E" => Some(magnitude),
        "S" | "W" => Some(-magnitude),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RMC: &str = "$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A";
    const GGA: &str = "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47";

    #[test]
    fn rmc_gives_position_and_course() {
        let p = parse(RMC).unwrap();
        assert!((p.lat - 48.1173).abs() < 1e-4);
        assert!((p.lng - 11.516_666).abs() < 1e-4);
        assert_eq!(p.course, Some(84.4));
    }

    #[test]
    fn gga_gives_position_without_course() {
        let p = parse(&format!("{GGA}\r\n")).unwrap();
        assert!((p.lat - 48.1173).abs() < 1e-4);
        assert_eq!(p.course, None);
    }

    #[test]
    fn bad_checksum_void_fix_and_other_sentences_give_nothing() {
        assert_eq!(parse(&RMC.replace("*6A", "*00")), None);
        assert_eq!(parse("$GPRMC,,V,,,,,,,,,,N*53"), None);
        assert_eq!(parse("$GPHDT,90.0,T*0C"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn southern_western_hemispheres_are_negative() {
        assert!((coordinate("3351.000", "S").unwrap() + 33.85).abs() < 1e-9);
        assert!((coordinate("15112.000", "W").unwrap() + 151.2).abs() < 1e-9);
    }
}
