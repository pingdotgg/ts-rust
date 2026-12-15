//! The clock of Go `time.Local` (go1.27.1 `time/zoneinfo.go`,
//! `zoneinfo_read.go`, `zoneinfo_unix.go`, `zoneinfo_windows.go`), for the
//! time that the watch status and the server log print.
//!
//! PORT: of a zone only the offset is read, so the zone names, the start and
//! the end of a zone, and the cache of `Location` are not ported. The wasm
//! build has no zone file: its hosts (npm/wasm/core.js) give the module no
//! directory (`fd_prestat_get`), so `time.Local` is UTC, as in Go when it
//! finds no zone file.

use std::time::{SystemTime, UNIX_EPOCH};

const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 60 * SECONDS_PER_MINUTE;
const SECONDS_PER_DAY: i64 = 24 * SECONDS_PER_HOUR;

/// Go `time.Time.Clock` and `Nanosecond`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub nanosecond: u32,
}

/// The clock at `t` in Go `time.Local`.
#[must_use]
pub fn local_clock(t: SystemTime) -> Clock {
    let (sec, nanosecond) = match t.duration_since(UNIX_EPOCH) {
        Ok(after) => (after.as_secs() as i64, after.subsec_nanos()),
        Err(err) => {
            let before = err.duration();
            let sec = -(before.as_secs() as i64);
            match before.subsec_nanos() {
                0 => (sec, 0),
                nanos => (sec - 1, 1_000_000_000 - nanos),
            }
        }
    };
    let second = (sec + local_offset(sec)).rem_euclid(SECONDS_PER_DAY);
    Clock {
        hour: second / SECONDS_PER_HOUR,
        minute: second % SECONDS_PER_HOUR / SECONDS_PER_MINUTE,
        second: second % SECONDS_PER_MINUTE,
        nanosecond,
    }
}

/// The seconds east of UTC of Go `time.Local` at the Unix time `sec`.
#[cfg(target_family = "wasm")]
fn local_offset(_sec: i64) -> i64 {
    0
}

#[cfg(unix)]
fn local_offset(sec: i64) -> i64 {
    // Go: time/zoneinfo.go:88 localLoc, :89 localOnce, :91 (*Location).get
    static LOCAL: goport_cell::once::OnceLock<zoneinfo::Location> =
        goport_cell::once::OnceLock::new();
    LOCAL.get_or_init(zoneinfo::init_local).offset(sec)
}

// Go: time/zoneinfo_windows.go:230 initLocal
// PORT: Go calls `GetTimeZoneInformation` and makes the zone from the
// Windows standard and daylight rules. jiff asks Windows for the zone key
// name (`GetDynamicTimeZoneInformation`), maps it to an IANA name (CLDR
// windowsZones) and takes that zone from the zone data in the binary. For a
// mapped zone, both give the same civil time now. On failure both fall back
// to UTC.
// DIVERGES: jiff reads `TZ` first; Go on Windows does not read it. The
// logger test `log_time_is_local_time` sets `TZ`, so on Windows it needs
// this. A Windows zone with no IANA name in jiff's table gives UTC, and jiff
// does not read the Windows setting that turns off daylight saving time.
// Go's exact path needs `unsafe` FFI, which the workspace forbids.
#[cfg(windows)]
fn local_offset(sec: i64) -> i64 {
    use jiff::{Timestamp, tz::TimeZone};
    static LOCAL: goport_cell::once::OnceLock<TimeZone> = goport_cell::once::OnceLock::new();
    let Ok(timestamp) = Timestamp::from_second(sec) else {
        crate::unported!("Time.Format of a time outside years -9999 to 9999");
    };
    let zone = LOCAL.get_or_init(|| TimeZone::try_system().unwrap_or(TimeZone::UTC));
    zone.to_offset(timestamp).seconds().into()
}

/// Go `time.Location` from the zone files of the system.
#[cfg(unix)]
mod zoneinfo {
    use super::{SECONDS_PER_DAY, SECONDS_PER_HOUR, SECONDS_PER_MINUTE};

    // Go: time/zoneinfo.go:26 Location
    /// Go `time.Location`. UTC has no zone.
    #[derive(Default)]
    pub(super) struct Location {
        zones: Vec<Zone>,
        /// Go `tx`: when each transition is, and the index of its zone.
        transitions: Vec<(i64, u8)>,
        /// The rule for the time after the last transition, in the format of
        /// the `TZ` variable without a colon.
        extend: Vec<u8>,
    }

    // Go: time/zoneinfo.go:55 zone
    struct Zone {
        /// Seconds east of UTC.
        offset: i64,
        is_dst: bool,
    }

    // Go: time/zoneinfo_unix.go:21 platformZoneSources
    // Many systems use /usr/share/zoneinfo, Solaris 2 has
    // /usr/share/lib/zoneinfo, IRIX 6 has /usr/lib/locale/TZ,
    // NixOS has /etc/zoneinfo.
    const PLATFORM_ZONE_SOURCES: &[&str] = &[
        "/usr/share/zoneinfo/",
        "/usr/share/lib/zoneinfo/",
        "/usr/lib/locale/TZ/",
        "/etc/zoneinfo",
    ];

    // Go: time/zoneinfo_unix.go:28 initLocal
    // PORT: Go `syscall.Getenv` gives the raw bytes of the value; so does
    // `as_encoded_bytes` on Unix.
    pub(super) fn init_local() -> Location {
        // consult $TZ to find the time zone to use.
        // no $TZ means use the system default /etc/localtime.
        // $TZ="" means use UTC.
        // $TZ="foo" or $TZ=":foo" if foo is an absolute path, then the file pointed
        // by foo will be used to initialize timezone; otherwise, file
        // /usr/share/zoneinfo/foo will be used.

        let tz = std::env::var_os("TZ");
        let tz = tz.as_ref().map(|tz| tz.as_encoded_bytes());
        let location = match tz.map(|tz| tz.strip_prefix(b":").unwrap_or(tz)) {
            None => load_location(b"localtime", &["/etc"]),
            Some(tz) if tz.starts_with(b"/") => load_location(tz, &[""]),
            Some(tz) if !tz.is_empty() && tz != b"UTC" => load_location(tz, PLATFORM_ZONE_SOURCES),
            Some(_) => None,
        };
        // Fall back to UTC.
        location.unwrap_or_default()
    }

    // Go: time/zoneinfo_read.go:531 loadLocation
    // PORT: `initLocal` reads only whether it failed, so the Go first-error
    // bookkeeping is dropped. After the sources Go tries the embedded
    // `time/tzdata`, which tsgo does not import, and
    // `runtime.GOROOT()/lib/time/zoneinfo.zip`. The port has no Go root, so
    // that zip is not ported. It changes the result only for a zone name that
    // no system source has.
    fn load_location(name: &[u8], sources: &[&str]) -> Option<Location> {
        let mut data = sources
            .iter()
            .filter_map(|source| load_tzinfo(name, source));
        data.find_map(|data| load_location_from_tz_data(&data))
    }

    // Go: time/zoneinfo_read.go:520 loadTzinfo
    // Go: time/zoneinfo_read.go:367 loadTzinfoFromDirOrZip
    // PORT: Go reads a source that ends in "tzdata" (Android) or ".zip" as an
    // archive. No source in `initLocal` does, so only the directory case is
    // ported.
    fn load_tzinfo(name: &[u8], source: &str) -> Option<Vec<u8>> {
        let mut path = Vec::new();
        if !source.is_empty() {
            path.extend_from_slice(source.as_bytes());
            path.push(b'/');
        }
        path.extend_from_slice(name);
        read_file(&path)
    }

    // Go: time/zoneinfo_read.go:37 maxFileSize
    const MAX_FILE_SIZE: usize = 10 << 20;

    // Go: time/zoneinfo_read.go:575 readFile
    // PORT: the path is raw bytes, as in Go. Go stops reading past
    // `maxFileSize` and fails; this reads the file and then checks the size.
    fn read_file(name: &[u8]) -> Option<Vec<u8>> {
        use std::os::unix::ffi::OsStrExt;
        let data = std::fs::read(std::ffi::OsStr::from_bytes(name)).ok()?;
        (data.len() <= MAX_FILE_SIZE).then_some(data)
    }

    /// Go `dataIO.read`: takes `n` bytes from `data`.
    // Go: time/zoneinfo_read.go:57 (*dataIO).read
    fn read<'a>(data: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        data.split_off(..n)
    }

    /// Go `dataIO.big4`.
    // Go: time/zoneinfo_read.go:68 (*dataIO).big4
    fn big4(data: &mut &[u8]) -> Option<u32> {
        let (bytes, rest) = data.split_first_chunk()?;
        *data = rest;
        Some(u32::from_be_bytes(*bytes))
    }

    // Go: time/zoneinfo_read.go:118 LoadLocationFromTZData
    /// The location of a TZif file. `None` is Go `errBadData`.
    fn load_location_from_tz_data(mut data: &[u8]) -> Option<Location> {
        let d = &mut data;
        // 4-byte magic "TZif", 1-byte version, then 15 bytes of padding
        if read(d, 4)? != b"TZif" {
            return None;
        }
        let is64 = match read(d, 16)?[0] {
            0 => false,
            b'2' | b'3' => true,
            _ => return None,
        };

        // six big-endian 32-bit integers:
        //	number of UTC/local indicators
        //	number of standard/wall indicators
        //	number of leap seconds
        //	number of transition times
        //	number of local time zones
        //	number of characters of time zone abbrev strings
        let counts = |d: &mut &[u8]| {
            let mut n = [0; 6];
            for n in &mut n {
                *n = big4(d)? as usize;
            }
            Some(n)
        };
        let [
            mut utc_local,
            mut std_wall,
            mut leap,
            mut time,
            mut zone,
            mut char,
        ] = counts(d)?;

        // If we have version 2 or 3, then the data is first written out
        // in a 32-bit format, then written out again in a 64-bit format.
        // Skip the 32-bit format and read the 64-bit one, as it can
        // describe a broader range of dates.
        if is64 {
            // Skip the 32-bit data, and the second header.
            let skip = time * 5 + zone * 6 + char + leap * 8 + std_wall + utc_local;
            read(d, skip + 4 + 16)?;
            // Read the counts again, they can differ.
            [utc_local, std_wall, leap, time, zone, char] = counts(d)?;
        }
        let size = if is64 { 8 } else { 4 };

        // Transition times.
        let tx_times = read(d, time * size)?;
        // Time zone indices for transition times.
        let tx_zones = read(d, time)?;
        // Zone info structures
        let zone_data = read(d, zone * 6)?;
        // Time zone abbreviations, leap-second time pairs, and whether tx
        // times associated with local time types are specified as standard
        // time or wall time, and as UTC or local time.
        read(d, char + leap * (size + 4) + std_wall + utc_local)?;

        let extend = match *d {
            [b'\n', extend @ .., b'\n'] if !extend.is_empty() => extend.to_vec(),
            _ => Vec::new(),
        };

        // Now we can build up a useful data structure.
        // First the zone information.
        //	utcoff[4] isdst[1] nameindex[1]
        let (zone_data, _) = zone_data.as_chunks::<6>();
        if zone_data.iter().any(|z| usize::from(z[5]) >= char) {
            return None;
        }
        let zones: Vec<Zone> = zone_data
            .iter()
            .map(|&[a, b, c, d, is_dst, _]| Zone {
                offset: i32::from_be_bytes([a, b, c, d]).into(),
                is_dst: is_dst != 0,
            })
            .collect();
        // Reject tzdata files with no zones. There's nothing useful in them.
        if zones.is_empty() || tx_zones.iter().any(|&z| usize::from(z) >= zones.len()) {
            return None;
        }

        // Now the transition time info.
        let times = tx_times.chunks_exact(size).map(|time| match *time {
            [a, b, c, d] => i32::from_be_bytes([a, b, c, d]).into(),
            _ => i64::from_be_bytes(time.try_into().expect("8 bytes")),
        });
        let mut transitions: Vec<(i64, u8)> = times.zip(tx_zones.iter().copied()).collect();
        if transitions.is_empty() {
            // Build fake transition to cover all time.
            // This happens in fixed locations like "Etc/GMT0".
            transitions.push((i64::MIN, 0));
        }
        Some(Location {
            zones,
            transitions,
            extend,
        })
    }

    impl Location {
        // Go: time/zoneinfo.go:144 (*Location).lookup
        /// The seconds east of UTC at the Unix time `sec`.
        pub(super) fn offset(&self, sec: i64) -> i64 {
            if self.zones.is_empty() {
                return 0;
            }
            // The transitions until `sec`.
            let done = self.transitions.partition_point(|&(when, _)| when <= sec);
            if done == 0 {
                return self.zones[self.lookup_first_zone()].offset;
            }
            // If we're at the end of the known zone transitions,
            // try the extend string.
            if done == self.transitions.len()
                && let Some(offset) = tzset(&self.extend, sec)
            {
                return offset;
            }
            self.zones[usize::from(self.transitions[done - 1].1)].offset
        }

        // Go: time/zoneinfo.go:227 (*Location).lookupFirstZone
        // lookupFirstZone returns the index of the time zone to use for times
        // before the first transition time, or when there are no transition
        // times.
        fn lookup_first_zone(&self) -> usize {
            // Case 1: the first zone is unused by the transitions.
            if self.transitions.iter().all(|&(_, zone)| zone != 0) {
                return 0;
            }
            // Case 2: the first transition is to a zone in daylight time. Use
            // the first non-daylight-time zone before and closest to it.
            let first = usize::from(self.transitions[0].1);
            if self.zones[first].is_dst
                && let Some(zone) = self.zones[..first].iter().rposition(|zone| !zone.is_dst)
            {
                return zone;
            }
            // Case 3: the first zone that is not daylight time. Case 4: the
            // first zone.
            self.zones.iter().position(|zone| !zone.is_dst).unwrap_or(0)
        }
    }

    // Go: time/zoneinfo.go:277 tzset
    /// The offset at the Unix time `sec` by the rule `s`, for example
    /// `PST8PDT,M3.2.0,M11.1.0`. `None`: the rule is not valid.
    fn tzset(mut s: &[u8], sec: i64) -> Option<i64> {
        let s = &mut s;
        tzset_name(s)?;
        // The numbers in the tzset string are added to local time to get UTC,
        // but our offsets are added to UTC to get local time,
        // so we negate the number we see here.
        let std_offset = -tzset_offset(s)?;
        if matches!(s.first(), None | Some(b',')) {
            // No daylight savings time.
            return Some(std_offset);
        }
        tzset_name(s)?;
        let dst_offset = match s.first() {
            None | Some(b',') => std_offset + SECONDS_PER_HOUR,
            Some(_) => -tzset_offset(s)?, // as with std_offset, above
        };
        if s.is_empty() {
            // Default DST rules per tzcode.
            *s = b",M3.2.0,M11.1.0";
        }
        // The TZ definition does not mention ';' here but tzcode accepts it.
        if !matches!(s.split_off_first(), Some(b',' | b';')) {
            return None;
        }
        let start_rule = tzset_rule(s)?;
        if s.split_off_first() != Some(&b',') {
            return None;
        }
        let end_rule = tzset_rule(s)?;
        if !s.is_empty() {
            return None;
        }

        // The year of `sec` and its first day. The guess from the mean length
        // of a year is at most one year off.
        let day = sec.div_euclid(SECONDS_PER_DAY);
        let mut year = 1970 + (day * 400).div_euclid(146_097);
        if day < days_since_epoch(year) {
            year -= 1;
        } else if day >= days_since_epoch(year + 1) {
            year += 1;
        }
        let ysec = (day - days_since_epoch(year)) * SECONDS_PER_DAY + sec % SECONDS_PER_DAY;

        let start_sec = tzrule_time(year, &start_rule, std_offset);
        let end_sec = tzrule_time(year, &end_rule, dst_offset);
        // The southern hemisphere has standard time in the middle of the year.
        let (start, end, inside, outside) = if end_sec < start_sec {
            (end_sec, start_sec, std_offset, dst_offset)
        } else {
            (start_sec, end_sec, dst_offset, std_offset)
        };
        Some(if (start..end).contains(&ysec) {
            inside
        } else {
            outside
        })
    }

    // Go: time/time.go daysSinceEpoch
    /// The days from 1970-01-01 to the first day of `year`.
    fn days_since_epoch(year: i64) -> i64 {
        let y = year - 1;
        y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) - 719_162
    }

    // Go: time/zoneinfo.go:372 tzsetName
    /// Takes the timezone name at the start of the tzset string `s`.
    fn tzset_name(s: &mut &[u8]) -> Option<()> {
        if s.first() == Some(&b'<') {
            let end = s.iter().position(|&c| c == b'>')?;
            read(s, end + 1)?;
            return Some(());
        }
        let is_end = |c: &u8| matches!(c, b'0'..=b'9' | b',' | b'-' | b'+');
        let end = s.iter().position(is_end).unwrap_or(s.len());
        read(s, end)?;
        (end >= 3).then_some(())
    }

    // Go: time/zoneinfo.go:405 tzsetOffset
    /// Takes the timezone offset (seconds) at the start of the tzset string
    /// `s`.
    fn tzset_offset(s: &mut &[u8]) -> Option<i64> {
        let sign = if s.first() == Some(&b'-') { -1 } else { 1 };
        if matches!(s.first(), Some(b'+' | b'-')) {
            read(s, 1)?;
        }
        // The tzdata code permits values up to 24 * 7 here,
        // although POSIX does not.
        let mut offset = tzset_num(s, 0, 24 * 7)? * SECONDS_PER_HOUR;
        for unit in [SECONDS_PER_MINUTE, 1] {
            if s.first() != Some(&b':') {
                break;
            }
            read(s, 1)?;
            offset += tzset_num(s, 0, 59)? * unit;
        }
        Some(sign * offset)
    }

    // Go: time/zoneinfo.go:463 ruleKind, :472 rule
    /// A rule of a tzset string: a day of the year, and the time of the
    /// transition on that day.
    struct Rule {
        day: RuleDay,
        time: i64,
    }

    enum RuleDay {
        /// 1 to 365: a leap day is not counted.
        Julian(i64),
        /// 0 to 365: a leap day is counted.
        DayOfYear(i64),
        MonthWeekDay {
            month: i64,
            week: i64,
            day: i64,
        },
    }

    // Go: time/zoneinfo.go:482 tzsetRule
    /// Takes a rule from the tzset string `s`.
    fn tzset_rule(s: &mut &[u8]) -> Option<Rule> {
        let day = match s.first()? {
            b'J' => {
                read(s, 1)?;
                RuleDay::Julian(tzset_num(s, 1, 365)?)
            }
            b'M' => {
                read(s, 1)?;
                let month = tzset_num(s, 1, 12)?;
                if s.split_off_first() != Some(&b'.') {
                    return None;
                }
                let week = tzset_num(s, 1, 5)?;
                if s.split_off_first() != Some(&b'.') {
                    return None;
                }
                let day = tzset_num(s, 0, 6)?;
                RuleDay::MonthWeekDay { month, week, day }
            }
            _ => RuleDay::DayOfYear(tzset_num(s, 0, 365)?),
        };
        let mut time = 2 * SECONDS_PER_HOUR; // 2am is the default
        if s.first() == Some(&b'/') {
            read(s, 1)?;
            time = tzset_offset(s)?;
        }
        Some(Rule { day, time })
    }

    // Go: time/zoneinfo.go:548 tzsetNum
    /// Takes a number between `min` and `max` from the tzset string `s`.
    fn tzset_num(s: &mut &[u8], min: i64, max: i64) -> Option<i64> {
        let len = s.iter().take_while(|c| c.is_ascii_digit()).count();
        let mut num = 0;
        for digit in read(s, len)? {
            num = num * 10 + i64::from(digit - b'0');
            if num > max {
                return None;
            }
        }
        (len > 0 && num >= min).then_some(num)
    }

    // Go: time/zoneinfo.go:578 tzruleTime
    /// The seconds from the start of `year` to when `rule` takes effect, with
    /// the offset `off` before it.
    fn tzrule_time(year: i64, rule: &Rule, off: i64) -> i64 {
        // Go: time/time.go daysBefore
        const DAYS_BEFORE: [i64; 13] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334, 365];
        let is_leap = days_since_epoch(year + 1) - days_since_epoch(year) == 366;
        let day = match rule.day {
            RuleDay::Julian(day) => day - 1 + i64::from(is_leap && day >= 60),
            RuleDay::DayOfYear(day) => day,
            RuleDay::MonthWeekDay { month, week, day } => {
                // The days before the month and after it.
                let start = DAYS_BEFORE[month as usize - 1] + i64::from(is_leap && month > 2);
                let end = DAYS_BEFORE[month as usize] + i64::from(is_leap && month > 1);
                // 1970-01-01 was a Thursday. `first` is the first day `day`
                // of the week in the month; week 5 is the last such day.
                let day_of_week = (days_since_epoch(year) + start + 4).rem_euclid(7);
                let first = (day - day_of_week).rem_euclid(7);
                let weeks = (end - start - 1 - first) / 7;
                start + first + 7 * weeks.min(week - 1)
            }
        };
        day * SECONDS_PER_DAY + rule.time - off
    }
}
