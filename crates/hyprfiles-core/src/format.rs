//! Human readable formatting helpers.

/// Format a byte count with binary units (B, KiB, MiB, GiB, TiB).
///
/// Values below 100 use one decimal, larger values are rounded to integers.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Format a transfer rate, e.g. `1.5 MiB/s`.
pub fn format_speed(bytes_per_second: f64) -> String {
    if !bytes_per_second.is_finite() || bytes_per_second <= 0.0 {
        return "0 B/s".to_string();
    }
    format!("{}/s", format_size(bytes_per_second.round() as u64))
}

/// Format an ETA in seconds as a compact duration.
pub fn format_eta(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds} s")
    } else if seconds < 3600 {
        format!("{} min {:02} s", seconds / 60, seconds % 60)
    } else {
        format!("{} h {:02} min", seconds / 3600, (seconds % 3600) / 60)
    }
}

/// Format a UNIX mode (with or without file type bits) as `drwxr-xr-x`.
pub fn format_mode(mode: u32) -> String {
    let type_char = match mode & 0o170000 {
        0o040000 => 'd',
        0o120000 => 'l',
        0o060000 => 'b',
        0o020000 => 'c',
        0o010000 => 'p',
        0o140000 => 's',
        _ => '-',
    };
    let mut out = String::with_capacity(10);
    out.push(type_char);
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 0o7;
        out.push(if bits & 0o4 != 0 { 'r' } else { '-' });
        out.push(if bits & 0o2 != 0 { 'w' } else { '-' });
        out.push(match (bits & 0o1 != 0, shift) {
            (true, 6) if mode & 0o4000 != 0 => 's',
            (false, 6) if mode & 0o4000 != 0 => 'S',
            (true, 3) if mode & 0o2000 != 0 => 's',
            (false, 3) if mode & 0o2000 != 0 => 'S',
            (true, 0) if mode & 0o1000 != 0 => 't',
            (false, 0) if mode & 0o1000 != 0 => 'T',
            (true, _) => 'x',
            (false, _) => '-',
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_formatting() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1024), "1.0 KiB");
        assert_eq!(format_size(1536), "1.5 KiB");
        assert_eq!(format_size(1024 * 1024), "1.0 MiB");
        assert_eq!(format_size(150 * 1024 * 1024), "150 MiB");
        assert_eq!(format_size(3 * 1024_u64.pow(4)), "3.0 TiB");
    }

    #[test]
    fn speed_and_eta() {
        assert_eq!(format_speed(0.0), "0 B/s");
        assert_eq!(format_speed(1536.0), "1.5 KiB/s");
        assert_eq!(format_speed(f64::NAN), "0 B/s");
        assert_eq!(format_eta(42), "42 s");
        assert_eq!(format_eta(125), "2 min 05 s");
        assert_eq!(format_eta(7320), "2 h 02 min");
    }

    #[test]
    fn mode_formatting() {
        assert_eq!(format_mode(0o100644), "-rw-r--r--");
        assert_eq!(format_mode(0o040755), "drwxr-xr-x");
        assert_eq!(format_mode(0o4755), "-rwsr-xr-x");
        assert_eq!(format_mode(0o1777), "-rwxrwxrwt");
        assert_eq!(format_mode(0o000), "----------");
        assert_eq!(format_mode(0o120777), "lrwxrwxrwx");
    }
}
