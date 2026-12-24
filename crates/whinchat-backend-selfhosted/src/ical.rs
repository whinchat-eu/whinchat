// SPDX-FileCopyrightText: Copyright the Whinchat contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! iCalendar (RFC 5545), as far as events need it: reading a resource into
//! components and properties, expanding the events of a range (recurrence
//! rules included, bounded), and writing or patching a `VEVENT`.
//!
//! Input is untrusted (a server's answer), so everything is bounded: the size
//! of the text, the number of lines, the depth of components, the number of
//! events a series gives for one query. Nothing in here panics on any input
//! and nothing reads a file except a time zone name that passed
//! [`valid_zone_name`] (the time zone database).
//!
//! Recurrence: `DAILY`, `WEEKLY`, `MONTHLY` and `YEARLY` with `INTERVAL`,
//! `COUNT`, `UNTIL`, `BYDAY` (with ordinals in monthly and yearly rules),
//! `BYMONTHDAY`, `BYMONTH`, `EXDATE`, `RDATE` and `RECURRENCE-ID` overrides.
//! A rule with parts that are not supported (`BYSETPOS`, `BYWEEKNO`,
//! `BYYEARDAY`, `HOURLY` and finer) gives its first event only.
//!
//! Time zones: an IANA name (also behind a path prefix), a few Windows names,
//! or the fixed offset of the `VTIMEZONE` the file carries; a name that is
//! none of these reads as UTC. A floating time reads as UTC. An all-day event
//! starts at UTC midnight of its first day and ends at UTC midnight after its
//! last (the calendar's zone is not known to this reader).

use whinchat_protocol::{BusyStatus, CalendarEvent, TimeRange};

/// The largest resource read.
pub const MAX_TEXT: usize = 4 << 20;
/// The most logical lines read.
pub const MAX_LINES: usize = 60_000;
/// The longest logical line.
pub const MAX_LINE: usize = 128 << 10;
/// The deepest nesting of components.
pub const MAX_DEPTH: usize = 6;
/// The most events one resource gives for one query (all its series and
/// overrides together).
pub const MAX_INSTANCES: usize = 2_000;
/// The longest title, place and organizer name read: what an event may carry
/// when it is written back.
pub const MAX_TITLE: usize = 2_000;
/// The most candidate dates one series examines for one query.
const MAX_STEPS: usize = 120_000;
/// The property that marks an event this program made for a sync.
pub const ORIGIN_PROPERTY: &str = "X-WHINCHAT-ORIGIN";

const DAY_S: i64 = 86_400;
const DAY_MS: i64 = DAY_S * 1000;
/// The longest event read: ten thousand years.
const MAX_LEN_MS: i64 = 10_000 * 366 * DAY_MS;

/// Why a text is not an iCalendar object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    TooLarge,
    TooManyLines,
    LineTooLong,
    TooDeep,
    /// `END` without its `BEGIN`, or of another component.
    Mismatch,
    /// The text ended inside a component.
    Unclosed,
    /// No `VCALENDAR` in it.
    Empty,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "the calendar data is too large",
            Self::TooManyLines => "the calendar data has too many lines",
            Self::LineTooLong => "a line of the calendar data is too long",
            Self::TooDeep => "the calendar data is nested too deeply",
            Self::Mismatch => "the calendar data is malformed",
            Self::Unclosed => "the calendar data ends too early",
            Self::Empty => "the data holds no calendar",
        })
    }
}

/// One property of a component. Names are upper case; parameter values and the
/// value are kept as they were written (escapes and quotes included), so a
/// patched resource keeps what it does not change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prop {
    pub name: String,
    pub params: Vec<(String, String)>,
    pub value: String,
}

impl Prop {
    pub fn new(name: &str, value: &str) -> Self {
        Self {
            name: name.to_ascii_uppercase(),
            params: Vec::new(),
            value: value.to_string(),
        }
    }

    pub fn with_param(mut self, name: &str, value: &str) -> Self {
        self.params
            .push((name.to_ascii_uppercase(), value.to_string()));
        self
    }

    /// The first parameter called `name` (upper case), unquoted.
    pub fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.trim_matches('"'))
    }

    /// The value as text: escapes undone.
    pub fn text(&self) -> String {
        unescape(&self.value)
    }
}

/// A component with its properties and sub-components.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Component {
    pub name: String,
    pub props: Vec<Prop>,
    pub children: Vec<Component>,
}

impl Component {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_ascii_uppercase(),
            ..Self::default()
        }
    }

    pub fn prop(&self, name: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Prop> + 'a {
        self.props.iter().filter(move |p| p.name == name)
    }

    /// Every component called `name` below this one (not this one).
    pub fn find_all<'a>(&'a self, name: &str, out: &mut Vec<&'a Component>) {
        for c in &self.children {
            if c.name == name {
                out.push(c);
            }
            c.find_all(name, out);
        }
    }

    /// Replaces the property of that name (all of them) or adds it.
    pub fn set(&mut self, p: Prop) {
        let at = self.props.iter().position(|x| x.name == p.name);
        self.props.retain(|x| x.name != p.name);
        match at {
            Some(i) if i <= self.props.len() => self.props.insert(i, p),
            _ => self.props.push(p),
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.props.retain(|x| x.name != name);
    }
}

// ---- reading ----

/// Splits a text into logical lines (folds undone), bounded.
fn unfold(text: &str) -> Result<Vec<String>, ParseError> {
    if text.len() > MAX_TEXT {
        return Err(ParseError::TooLarge);
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines: Vec<String> = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(rest) = raw.strip_prefix([' ', '\t'])
            && let Some(last) = lines.last_mut()
        {
            if last.len() + rest.len() > MAX_LINE {
                return Err(ParseError::LineTooLong);
            }
            last.push_str(rest);
            continue;
        }
        if raw.len() > MAX_LINE {
            return Err(ParseError::LineTooLong);
        }
        if !raw.is_empty() {
            if lines.len() >= MAX_LINES {
                return Err(ParseError::TooManyLines);
            }
            lines.push(raw.to_string());
        }
    }
    Ok(lines)
}

/// One content line: name, parameters, value. `None` for a line that is none.
fn content_line(line: &str) -> Option<Prop> {
    let name_end = line.find([';', ':'])?;
    let name = &line[..name_end];
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    let mut params = Vec::new();
    let mut rest = &line[name_end..];
    // `rest` starts with `;` (a parameter follows) or `:` (the value).
    while let Some(after) = rest.strip_prefix(';') {
        let eq = after.find(['=', ':', ';']);
        let Some(eq) = eq.filter(|&i| after.as_bytes()[i] == b'=') else {
            // A parameter without a value: skip to the next separator.
            let skip = after.find([';', ':'])?;
            rest = &after[skip..];
            continue;
        };
        let pname = after[..eq].to_ascii_uppercase();
        let value_start = &after[eq + 1..];
        // The value ends at the first `;` or `:` outside quotes.
        let mut in_quotes = false;
        let mut end = None;
        for (i, b) in value_start.bytes().enumerate() {
            match b {
                b'"' => in_quotes = !in_quotes,
                b';' | b':' if !in_quotes => {
                    end = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let end = end?;
        params.push((pname, value_start[..end].to_string()));
        rest = &value_start[end..];
    }
    let value = rest.strip_prefix(':')?.to_string();
    Some(Prop {
        name: name.to_ascii_uppercase(),
        params,
        value,
    })
}

/// Reads a text into a root component whose children are the top-level
/// components (normally one `VCALENDAR`).
pub fn parse(text: &str) -> Result<Component, ParseError> {
    let lines = unfold(text)?;
    let mut stack = vec![Component::new("ROOT")];
    for line in &lines {
        let Some(p) = content_line(line) else {
            continue; // not a content line: ignored
        };
        match p.name.as_str() {
            "BEGIN" => {
                if stack.len() > MAX_DEPTH {
                    return Err(ParseError::TooDeep);
                }
                stack.push(Component::new(p.value.trim()));
            }
            "END" => {
                if stack.len() < 2 {
                    return Err(ParseError::Mismatch);
                }
                let done = stack.pop().ok_or(ParseError::Mismatch)?;
                if !done.name.eq_ignore_ascii_case(p.value.trim()) {
                    return Err(ParseError::Mismatch);
                }
                stack
                    .last_mut()
                    .ok_or(ParseError::Mismatch)?
                    .children
                    .push(done);
            }
            _ => stack.last_mut().ok_or(ParseError::Mismatch)?.props.push(p),
        }
    }
    if stack.len() != 1 {
        return Err(ParseError::Unclosed);
    }
    let root = stack.pop().ok_or(ParseError::Unclosed)?;
    if !root.children.iter().any(|c| c.name == "VCALENDAR") {
        return Err(ParseError::Empty);
    }
    Ok(root)
}

/// TEXT value: `\n`, `\,`, `\;`, `\\` undone.
pub fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

/// TEXT value for writing.
pub fn escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len() + 8);
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            '\n' | '\u{2028}' | '\u{2029}' => out.push_str("\\n"),
            '\r' => {}
            c if c.is_control() && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

// ---- dates and times ----

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if is_leap(y) {
                29
            } else {
                28
            }
        }
    }
}

/// Monday is 0.
fn weekday(day: i64) -> i64 {
    (day + 3).rem_euclid(7)
}

/// Where a time is read.
#[derive(Debug, Clone)]
pub enum Zone {
    /// UTC, a floating time, or a name that is not known.
    Utc,
    Tz(jiff::tz::TimeZone),
}

/// A time of a property: wall-clock seconds since 1970 as if UTC, whether it
/// is a date, and the zone it is read in.
#[derive(Debug, Clone)]
pub struct TimeVal {
    pub local_s: i64,
    pub all_day: bool,
    pub zone: Zone,
}

impl TimeVal {
    /// Milliseconds since the epoch (UTC); `None` for a time the zone does not know.
    pub fn ms(&self) -> Option<i64> {
        self.ms_of(self.local_s)
    }

    fn ms_of(&self, local_s: i64) -> Option<i64> {
        match &self.zone {
            Zone::Utc => local_s.checked_mul(1000),
            Zone::Tz(tz) => {
                let (y, mo, d) = civil_from_days(local_s.div_euclid(DAY_S));
                let tod = local_s.rem_euclid(DAY_S);
                let dt = jiff::civil::DateTime::new(
                    i16::try_from(y).ok()?,
                    i8::try_from(mo).ok()?,
                    i8::try_from(d).ok()?,
                    i8::try_from(tod / 3600).ok()?,
                    i8::try_from(tod % 3600 / 60).ok()?,
                    i8::try_from(tod % 60).ok()?,
                    0,
                )
                .ok()?;
                tz.to_timestamp(dt)
                    .ok()
                    .map(jiff::Timestamp::as_millisecond)
            }
        }
    }
}

/// A time zone name that may be looked up: letters, digits and `_+-/`, no
/// `..`, at most 64 characters.
pub fn valid_zone_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && !n.contains("..")
        && !n.starts_with('/')
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-' | b'/'))
}

const WINDOWS_ZONES: &[(&str, &str)] = &[
    ("w. europe standard time", "Europe/Berlin"),
    ("central europe standard time", "Europe/Budapest"),
    ("central european standard time", "Europe/Warsaw"),
    ("romance standard time", "Europe/Paris"),
    ("gmt standard time", "Europe/London"),
    ("greenwich standard time", "Atlantic/Reykjavik"),
    ("e. europe standard time", "Europe/Chisinau"),
    ("fle standard time", "Europe/Kyiv"),
    ("gtb standard time", "Europe/Bucharest"),
    ("russian standard time", "Europe/Moscow"),
    ("eastern standard time", "America/New_York"),
    ("central standard time", "America/Chicago"),
    ("mountain standard time", "America/Denver"),
    ("pacific standard time", "America/Los_Angeles"),
    ("india standard time", "Asia/Kolkata"),
    ("china standard time", "Asia/Shanghai"),
    ("tokyo standard time", "Asia/Tokyo"),
    ("aus eastern standard time", "Australia/Sydney"),
];

/// The zone a `TZID` names, with the `VTIMEZONE`s of the object as help.
fn zone_for(tzid: &str, vtimezones: &[&Component]) -> Zone {
    let tzid = tzid.trim().trim_matches('"');
    if tzid.eq_ignore_ascii_case("UTC") || tzid.eq_ignore_ascii_case("GMT") {
        return Zone::Utc;
    }
    // "/mozilla.org/20070129_1/Europe/Berlin": the tail names the zone.
    let mut candidates = vec![tzid];
    let mut rest = tzid;
    while let Some((_, tail)) = rest.split_once('/') {
        if tail.is_empty() {
            break;
        }
        candidates.push(tail);
        rest = tail;
    }
    for c in candidates {
        if valid_zone_name(c)
            && let Ok(tz) = jiff::tz::TimeZone::get(c)
        {
            return Zone::Tz(tz);
        }
    }
    let lower = tzid.to_ascii_lowercase();
    if let Some((_, iana)) = WINDOWS_ZONES.iter().find(|(w, _)| *w == lower)
        && let Ok(tz) = jiff::tz::TimeZone::get(iana)
    {
        return Zone::Tz(tz);
    }
    // The file's own definition: the offset of its standard time (daylight
    // rules of a custom zone are not evaluated).
    for z in vtimezones {
        let same = z.prop("TZID").is_some_and(|p| p.value.trim() == tzid);
        if !same {
            continue;
        }
        let std = z
            .children
            .iter()
            .rev()
            .find(|c| c.name == "STANDARD")
            .or_else(|| z.children.first());
        if let Some(secs) = std
            .and_then(|c| c.prop("TZOFFSETTO"))
            .and_then(|p| parse_utc_offset(&p.value))
            && let Ok(off) = jiff::tz::Offset::from_seconds(secs)
        {
            return Zone::Tz(jiff::tz::TimeZone::fixed(off));
        }
    }
    Zone::Utc
}

fn parse_utc_offset(v: &str) -> Option<i32> {
    let v = v.trim();
    let (sign, digits) = match v.as_bytes().first()? {
        b'+' => (1, &v[1..]),
        b'-' => (-1, &v[1..]),
        _ => (1, v),
    };
    if !(digits.len() == 4 || digits.len() == 6) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| digits[r].parse::<i32>().ok();
    let secs = n(0..2)? * 3600 + n(2..4)? * 60 + if digits.len() == 6 { n(4..6)? } else { 0 };
    (secs <= 18 * 3600).then_some(sign * secs)
}

/// `YYYYMMDD` or `YYYYMMDDTHHMMSS[Z]` as wall-clock seconds, a date flag and a
/// `Z` flag.
fn parse_datetime_value(v: &str) -> Option<(i64, bool, bool)> {
    let v = v.trim();
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let num = |s: &str| s.parse::<i64>().ok();
    if v.len() < 8 || !v.is_char_boundary(8) || !digits(&v[..8]) {
        return None;
    }
    let (y, m, d) = (num(&v[0..4])?, num(&v[4..6])?, num(&v[6..8])?);
    if !(1..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=days_in_month(y, m)).contains(&d)
    {
        return None;
    }
    let day = days_from_civil(y, m, d);
    if v.len() == 8 {
        return Some((day * DAY_S, true, false));
    }
    let rest = v[8..].strip_prefix(['T', 't'])?;
    let (time, utc) = match rest.strip_suffix(['Z', 'z']) {
        Some(t) => (t, true),
        None => (rest, false),
    };
    if !(time.len() == 6 || time.len() == 4) || !digits(time) {
        return None;
    }
    let (h, mi) = (num(&time[0..2])?, num(&time[2..4])?);
    let s = if time.len() == 6 {
        num(&time[4..6])?
    } else {
        0
    };
    if h > 23 || mi > 59 || s > 60 {
        return None;
    }
    Some((day * DAY_S + h * 3600 + mi * 60 + s.min(59), false, utc))
}

fn time_of(p: &Prop, vtimezones: &[&Component]) -> Option<TimeVal> {
    let (local_s, date, utc) = parse_datetime_value(&p.value)?;
    let value_date = p
        .param("VALUE")
        .is_some_and(|v| v.eq_ignore_ascii_case("DATE"));
    if value_date != date && p.param("VALUE").is_some() {
        return None;
    }
    let zone = if date || utc {
        Zone::Utc
    } else if let Some(t) = p.param("TZID") {
        zone_for(t, vtimezones)
    } else {
        Zone::Utc
    };
    Some(TimeVal {
        local_s,
        all_day: date,
        zone,
    })
}

/// `PT1H30M`, `P1D`, `P2W`, `-PT15M`: milliseconds.
fn parse_duration(v: &str) -> Option<i64> {
    let v = v.trim();
    let (neg, v) = match v.as_bytes().first()? {
        b'-' => (true, &v[1..]),
        b'+' => (false, &v[1..]),
        _ => (false, v),
    };
    let v = v.strip_prefix('P')?;
    let mut total: i64 = 0;
    let mut num: Option<i64> = None;
    let mut in_time = false;
    for c in v.chars() {
        match c {
            '0'..='9' => {
                num = Some(
                    num.unwrap_or(0)
                        .checked_mul(10)?
                        .checked_add(i64::from(c.to_digit(10)?))?,
                );
            }
            'T' => in_time = true,
            'W' | 'D' | 'H' | 'M' | 'S' => {
                let n = num.take()?;
                let unit = match (c, in_time) {
                    ('W', false) => 7 * DAY_MS,
                    ('D', false) => DAY_MS,
                    ('H', true) => 3_600_000,
                    ('M', true) => 60_000,
                    ('S', true) => 1000,
                    _ => return None,
                };
                total = total.checked_add(n.checked_mul(unit)?)?;
            }
            _ => return None,
        }
    }
    if num.is_some() {
        return None;
    }
    Some(if neg { -total } else { total })
}

// ---- recurrence ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Debug, Clone)]
struct Rrule {
    freq: Freq,
    interval: i64,
    count: Option<usize>,
    /// Wall-clock seconds, like [`TimeVal::local_s`], or the end of the day
    /// for a date.
    until_local_s: Option<i64>,
    until_utc: bool,
    by_day: Vec<(Option<i64>, i64)>,
    by_month_day: Vec<i64>,
    by_month: Vec<i64>,
    wkst: i64,
}

fn weekday_code(s: &str) -> Option<i64> {
    Some(match s {
        "MO" => 0,
        "TU" => 1,
        "WE" => 2,
        "TH" => 3,
        "FR" => 4,
        "SA" => 5,
        "SU" => 6,
        _ => return None,
    })
}

/// `None` for a rule this reader cannot expand.
fn parse_rrule(v: &str) -> Option<Rrule> {
    let mut r = Rrule {
        freq: Freq::Daily,
        interval: 1,
        count: None,
        until_local_s: None,
        until_utc: false,
        by_day: Vec::new(),
        by_month_day: Vec::new(),
        by_month: Vec::new(),
        wkst: 0,
    };
    let mut have_freq = false;
    for part in v.split(';') {
        let (k, val) = part.split_once('=')?;
        let k = k.trim().to_ascii_uppercase();
        let val = val.trim();
        match k.as_str() {
            "FREQ" => {
                r.freq = match val.to_ascii_uppercase().as_str() {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    _ => return None,
                };
                have_freq = true;
            }
            "INTERVAL" => {
                r.interval = val.parse::<i64>().ok().filter(|n| (1..=1000).contains(n))?;
            }
            "COUNT" => r.count = Some(val.parse::<usize>().ok().filter(|n| *n >= 1)?),
            "UNTIL" => {
                let (s, date, utc) = parse_datetime_value(val)?;
                r.until_local_s = Some(if date { s + DAY_S - 1 } else { s });
                r.until_utc = utc;
            }
            "BYDAY" => {
                for d in val.split(',') {
                    let d = d.trim().to_ascii_uppercase();
                    if d.len() < 2 || !d.is_char_boundary(d.len() - 2) {
                        return None;
                    }
                    let (ord, code) = d.split_at(d.len() - 2);
                    let ord = if ord.is_empty() {
                        None
                    } else {
                        Some(
                            ord.parse::<i64>()
                                .ok()
                                .filter(|n| *n != 0 && n.abs() <= 53)?,
                        )
                    };
                    r.by_day.push((ord, weekday_code(code)?));
                    if r.by_day.len() > 64 {
                        return None;
                    }
                }
            }
            "BYMONTHDAY" => {
                for d in val.split(',') {
                    r.by_month_day.push(
                        d.trim()
                            .parse::<i64>()
                            .ok()
                            .filter(|n| *n != 0 && n.abs() <= 31)?,
                    );
                    if r.by_month_day.len() > 64 {
                        return None;
                    }
                }
            }
            "BYMONTH" => {
                for d in val.split(',') {
                    r.by_month.push(
                        d.trim()
                            .parse::<i64>()
                            .ok()
                            .filter(|n| (1..=12).contains(n))?,
                    );
                }
            }
            "WKST" => r.wkst = weekday_code(&val.to_ascii_uppercase())?,
            // Not supported: the rule gives its first event only.
            _ => return None,
        }
    }
    have_freq.then_some(r)
}

/// The days (counted from 1970) of one month that the rule selects.
fn month_days(r: &Rrule, y: i64, m: i64, start_dom: i64) -> Vec<i64> {
    let dim = days_in_month(y, m);
    let first = days_from_civil(y, m, 1);
    let mut out: Vec<i64> = Vec::new();
    if !r.by_month_day.is_empty() {
        for &d in &r.by_month_day {
            let dom = if d > 0 { d } else { dim + 1 + d };
            if (1..=dim).contains(&dom) {
                out.push(first + dom - 1);
            }
        }
        if !r.by_day.is_empty() {
            out.retain(|&day| r.by_day.iter().any(|(_, w)| *w == weekday(day)));
        }
    } else if !r.by_day.is_empty() {
        for &(ord, w) in &r.by_day {
            let days_of_w: Vec<i64> = (first..first + dim).filter(|&d| weekday(d) == w).collect();
            match ord {
                None => out.extend(days_of_w),
                Some(n) if n > 0 => {
                    out.extend(days_of_w.get(usize::try_from(n - 1).unwrap_or(0)).copied());
                }
                Some(n) => {
                    let from_end = usize::try_from(-n).unwrap_or(0);
                    if from_end >= 1 && from_end <= days_of_w.len() {
                        out.push(days_of_w[days_of_w.len() - from_end]);
                    }
                }
            }
        }
    } else if start_dom <= dim {
        out.push(first + start_dom - 1);
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The wall-clock times (seconds) of the series, in order, from `start`.
/// Stops when `stop` says so, at the rule's end, or after the step bound.
fn series(r: &Rrule, start_local_s: i64, mut emit: impl FnMut(i64) -> bool) {
    let start_day = start_local_s.div_euclid(DAY_S);
    let tod = start_local_s.rem_euclid(DAY_S);
    let (sy, sm, sd) = civil_from_days(start_day);
    let mut produced = 0usize;
    let mut steps = 0usize;
    let mut take = |day: i64, emit: &mut dyn FnMut(i64) -> bool| -> bool {
        let t = day * DAY_S + tod;
        if t < start_local_s {
            return true;
        }
        if !r.until_utc && r.until_local_s.is_some_and(|u| t > u) {
            return false;
        }
        produced += 1;
        if r.count.is_some_and(|c| produced > c) {
            return false;
        }
        emit(t)
    };
    let month_ok = |m: i64| r.by_month.is_empty() || r.by_month.contains(&m);
    match r.freq {
        Freq::Daily => {
            let mut k = 0i64;
            loop {
                steps += 1;
                if steps > MAX_STEPS {
                    return;
                }
                let day = start_day + k * r.interval;
                k += 1;
                let (_, m, dom) = civil_from_days(day);
                let ok = month_ok(m)
                    && (r.by_day.is_empty() || r.by_day.iter().any(|(_, w)| *w == weekday(day)))
                    && (r.by_month_day.is_empty() || {
                        let dim = days_in_month(civil_from_days(day).0, m);
                        r.by_month_day
                            .iter()
                            .any(|&d| d == dom || (d < 0 && dim + 1 + d == dom))
                    });
                if ok && !take(day, &mut emit) {
                    return;
                }
                if day > start_day + 366 * 9999 {
                    return;
                }
            }
        }
        Freq::Weekly => {
            let week0 = start_day - (weekday(start_day) - r.wkst).rem_euclid(7);
            let weekdays: Vec<i64> = if r.by_day.is_empty() {
                vec![weekday(start_day)]
            } else {
                r.by_day.iter().map(|(_, w)| *w).collect()
            };
            let mut k = 0i64;
            loop {
                steps += 1;
                if steps > MAX_STEPS {
                    return;
                }
                let ws = week0 + k * 7 * r.interval;
                k += 1;
                let mut days: Vec<i64> = weekdays
                    .iter()
                    .map(|w| ws + (w - r.wkst).rem_euclid(7))
                    .collect();
                days.sort_unstable();
                days.dedup();
                for day in days {
                    let (_, m, _) = civil_from_days(day);
                    if month_ok(m) && !take(day, &mut emit) {
                        return;
                    }
                }
                if ws > start_day + 366 * 9999 {
                    return;
                }
            }
        }
        Freq::Monthly | Freq::Yearly => {
            let mut k = 0i64;
            loop {
                steps += 1;
                if steps > MAX_STEPS {
                    return;
                }
                let (y, months): (i64, Vec<i64>) = if r.freq == Freq::Monthly {
                    let idx = (sy * 12 + sm - 1) + k * r.interval;
                    let (y, m) = (idx.div_euclid(12), idx.rem_euclid(12) + 1);
                    (y, if month_ok(m) { vec![m] } else { Vec::new() })
                } else {
                    let months = if r.by_month.is_empty() {
                        vec![sm]
                    } else {
                        let mut m = r.by_month.clone();
                        m.sort_unstable();
                        m.dedup();
                        m
                    };
                    (sy + k * r.interval, months)
                };
                k += 1;
                if y > 9999 {
                    return;
                }
                for m in months {
                    for day in month_days(r, y, m, sd) {
                        if !take(day, &mut emit) {
                            return;
                        }
                    }
                }
            }
        }
    }
}

// ---- events ----

/// An event read from a resource, before expansion.
struct Vevent<'a> {
    c: &'a Component,
    start: TimeVal,
    start_ms: i64,
    /// Length in milliseconds.
    len_ms: i64,
    cancelled: bool,
}

fn vevent<'a>(c: &'a Component, vtimezones: &[&Component]) -> Option<Vevent<'a>> {
    let start = time_of(c.prop("DTSTART")?, vtimezones)?;
    let start_ms = start.ms()?;
    let len_ms = if let Some(end) = c.prop("DTEND").and_then(|p| time_of(p, vtimezones)) {
        end.ms()?.checked_sub(start_ms)?
    } else if let Some(d) = c.prop("DURATION").and_then(|p| parse_duration(&p.value)) {
        d
    } else if start.all_day {
        DAY_MS
    } else {
        0
    };
    // An end before the start is a malformed event: it keeps no length. A
    // length beyond any calendar is cut, so start plus length cannot overflow.
    let len_ms = if len_ms < 0 {
        0
    } else if start.all_day && len_ms == 0 {
        DAY_MS
    } else {
        len_ms.min(MAX_LEN_MS)
    };
    let status = c
        .prop("STATUS")
        .map(|p| p.value.trim().to_ascii_uppercase());
    Some(Vevent {
        c,
        start,
        start_ms,
        len_ms,
        cancelled: status.as_deref() == Some("CANCELLED"),
    })
}

fn overlaps(start: i64, end: i64, range: TimeRange) -> bool {
    if end > start {
        start < range.end_ms && end > range.start_ms
    } else {
        start >= range.start_ms && start < range.end_ms
    }
}

fn busy_status(c: &Component) -> BusyStatus {
    let x = c
        .prop("X-MICROSOFT-CDO-BUSYSTATUS")
        .map(|p| p.value.trim().to_ascii_uppercase());
    match x.as_deref() {
        Some("FREE") => return BusyStatus::Free,
        Some("TENTATIVE") => return BusyStatus::Tentative,
        Some("OOF") => return BusyStatus::OutOfOffice,
        Some("WORKINGELSEWHERE") => return BusyStatus::WorkingElsewhere,
        _ => {}
    }
    let status = c
        .prop("STATUS")
        .map(|p| p.value.trim().to_ascii_uppercase());
    if status.as_deref() == Some("TENTATIVE") {
        return BusyStatus::Tentative;
    }
    let transp = c
        .prop("TRANSP")
        .map(|p| p.value.trim().to_ascii_uppercase());
    if transp.as_deref() == Some("TRANSPARENT") {
        BusyStatus::Free
    } else {
        BusyStatus::Busy
    }
}

fn organizer_of(c: &Component) -> Option<String> {
    let p = c.prop("ORGANIZER")?;
    let name = p.param("CN").map(str::trim).filter(|n| !n.is_empty());

    name.map(ToString::to_string).or_else(|| {
        let v = p.value.trim();
        let v = v
            .strip_prefix("mailto:")
            .or_else(|| v.strip_prefix("MAILTO:"))
            .unwrap_or(v);
        (!v.is_empty()).then(|| v.to_string())
    })
}

fn meeting_url(c: &Component) -> Option<String> {
    ["CONFERENCE", "X-MICROSOFT-SKYPETEAMSMEETINGURL", "URL"]
        .iter()
        .filter_map(|n| c.prop(n))
        .map(|p| p.value.trim().to_string())
        .find(|v| v.starts_with("https://") && v.len() <= 2048)
}

/// One event of a range, as read: the event, the recurrence it is an instance
/// of (the start of the instance in ms), and the `UID`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    pub uid: String,
    /// `Some` for an instance of a series; the start it had in the series.
    pub recurrence_ms: Option<i64>,
    /// No id, calendar or etag yet.
    pub event: CalendarEvent,
}

/// A text of an event for display: empty is none, long is cut at [`MAX_TITLE`].
fn shown(t: String) -> Option<String> {
    (!t.is_empty()).then(|| t.chars().take(MAX_TITLE).collect())
}

/// The times of the parts of a list property (`EXDATE`, `RDATE`), each read
/// with the parameters of its line.
fn list_times<'a>(
    c: &'a Component,
    name: &'a str,
    vtz: &'a [&Component],
) -> impl Iterator<Item = i64> + 'a {
    c.all(name).flat_map(move |p| {
        p.value.split(',').filter_map(move |part| {
            let q = Prop {
                name: p.name.clone(),
                params: p.params.clone(),
                value: part.to_string(),
            };
            time_of(&q, vtz).and_then(|t| t.ms())
        })
    })
}

fn to_event(v: &Vevent<'_>, start_ms: i64, end_ms: i64, all_day: bool) -> CalendarEvent {
    let c = v.c;
    CalendarEvent {
        title: c.prop("SUMMARY").map(Prop::text).and_then(shown),
        start_ms,
        end_ms,
        all_day,
        busy_status: busy_status(c),
        organizer: organizer_of(c).and_then(shown),
        location: c.prop("LOCATION").map(Prop::text).and_then(shown),
        online_meeting_url: meeting_url(c),
        origin_marker: c
            .prop(ORIGIN_PROPERTY)
            .map(|p| p.text().trim().to_string())
            .filter(|m| !m.is_empty() && m.len() <= 256),
        recurring: c.prop("RRULE").is_some()
            || c.prop("RDATE").is_some()
            || c.prop("RECURRENCE-ID").is_some(),
        ..CalendarEvent::default()
    }
}

/// The events of `range` in a parsed object (recurring events expanded,
/// cancelled ones left out), unordered.
pub fn events_in_range(root: &Component, range: TimeRange) -> Vec<Instance> {
    let mut vtz = Vec::new();
    root.find_all("VTIMEZONE", &mut vtz);
    let mut comps = Vec::new();
    root.find_all("VEVENT", &mut comps);
    let events: Vec<(Vevent<'_>, String)> = comps
        .into_iter()
        .filter_map(|c| {
            // Copied into every instance: cut like the texts, or one long line made many.
            let uid = c
                .prop("UID")
                .map_or_default(|p| p.value.trim().chars().take(MAX_TITLE).collect());
            vevent(c, &vtz).map(|v| (v, uid))
        })
        .collect();
    let mut out = Vec::new();
    for (v, uid) in &events {
        if out.len() >= MAX_INSTANCES {
            break;
        }
        let is_override = v.c.prop("RECURRENCE-ID").is_some();
        if is_override {
            continue; // handled with its series (and on its own below)
        }
        let rule = v.c.prop("RRULE").and_then(|p| parse_rrule(&p.value));
        let has_series = v.c.prop("RRULE").is_some() || v.c.prop("RDATE").is_some();
        if !has_series {
            if !v.cancelled && overlaps(v.start_ms, v.start_ms + v.len_ms, range) {
                out.push(Instance {
                    uid: uid.clone(),
                    recurrence_ms: None,
                    event: to_event(v, v.start_ms, v.start_ms + v.len_ms, v.start.all_day),
                });
            }
            continue;
        }
        // The starts that overrides of this series replace, and excluded
        // starts (sorted, for a binary search).
        let mut excluded: Vec<i64> = events
            .iter()
            .filter(|(o, ouid)| ouid == uid && o.c.prop("RECURRENCE-ID").is_some())
            .filter_map(|(o, _)| time_of(o.c.prop("RECURRENCE-ID")?, &vtz)?.ms())
            .chain(list_times(v.c, "EXDATE", &vtz))
            .collect();
        excluded.sort_unstable();
        let mut starts: Vec<i64> = Vec::new();
        match &rule {
            Some(r) => {
                series(r, v.start.local_s, |local_s| {
                    let Some(ms) = (TimeVal {
                        local_s,
                        all_day: v.start.all_day,
                        zone: v.start.zone.clone(),
                    })
                    .ms() else {
                        return true;
                    };
                    // An UNTIL in UTC compares in UTC.
                    if r.until_utc && r.until_local_s.is_some_and(|u| ms > u.saturating_mul(1000)) {
                        return false;
                    }
                    if ms >= range.end_ms && ms > v.start_ms {
                        return false; // later starts cannot touch the range
                    }
                    if ms.saturating_add(v.len_ms) >= range.start_ms {
                        starts.push(ms);
                    }
                    starts.len() <= MAX_INSTANCES * 2
                });
            }
            None => starts.push(v.start_ms),
        }
        starts.extend(
            list_times(v.c, "RDATE", &vtz).filter(|ms| overlaps(*ms, ms + v.len_ms, range)),
        );
        starts.sort_unstable();
        starts.dedup();
        if v.cancelled {
            continue;
        }
        // (The texts are read once for the whole series.)
        let base = to_event(v, 0, 0, v.start.all_day);
        for ms in starts {
            if excluded.binary_search(&ms).is_ok() || !overlaps(ms, ms + v.len_ms, range) {
                continue;
            }
            if out.len() >= MAX_INSTANCES {
                break;
            }
            out.push(Instance {
                uid: uid.clone(),
                recurrence_ms: Some(ms),
                event: CalendarEvent {
                    start_ms: ms,
                    end_ms: ms + v.len_ms,
                    ..base.clone()
                },
            });
        }
    }
    // Overrides stand on their own: they replace an instance with their own time.
    for (o, uid) in &events {
        if out.len() >= MAX_INSTANCES {
            break;
        }
        let Some(rid) =
            o.c.prop("RECURRENCE-ID")
                .and_then(|p| time_of(p, &vtz))
                .and_then(|t| t.ms())
        else {
            continue;
        };
        if !o.cancelled && overlaps(o.start_ms, o.start_ms + o.len_ms, range) {
            out.push(Instance {
                uid: uid.clone(),
                recurrence_ms: Some(rid),
                event: to_event(o, o.start_ms, o.start_ms + o.len_ms, o.start.all_day),
            });
        }
    }
    out
}

// ---- writing ----

/// `YYYYMMDDTHHMMSSZ`.
pub fn utc_stamp(ms: i64) -> String {
    let s = ms.div_euclid(1000);
    let (y, m, d) = civil_from_days(s.div_euclid(DAY_S));
    let t = s.rem_euclid(DAY_S);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        t / 3600,
        t % 3600 / 60,
        t % 60
    )
}

/// `YYYYMMDD` of the UTC day.
pub fn date_stamp(ms: i64) -> String {
    let (y, m, d) = civil_from_days(ms.div_euclid(DAY_MS));
    format!("{y:04}{m:02}{d:02}")
}

/// Folds a line at 75 octets (at character boundaries), CRLF terminated.
pub fn fold(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + line.len() / 70 * 3 + 2);
    let mut used = 0usize;
    for c in line.chars() {
        let n = c.len_utf8();
        if used + n > 75 {
            out.push_str("\r\n ");
            used = 1;
        }
        out.push(c);
        used += n;
    }
    out.push_str("\r\n");
    out
}

fn write_prop(out: &mut String, p: &Prop) {
    let mut line = p.name.clone();
    for (n, v) in &p.params {
        line.push(';');
        line.push_str(n);
        line.push('=');
        line.push_str(v);
    }
    line.push(':');
    line.push_str(&p.value);
    out.push_str(&fold(&line));
}

fn write_component(out: &mut String, c: &Component) {
    out.push_str(&fold(&format!("BEGIN:{}", c.name)));
    for p in &c.props {
        write_prop(out, p);
    }
    for ch in &c.children {
        write_component(out, ch);
    }
    out.push_str(&fold(&format!("END:{}", c.name)));
}

/// The text of a parsed object.
pub fn write(root: &Component) -> String {
    let mut out = String::new();
    for c in &root.children {
        write_component(&mut out, c);
    }
    out
}

/// The properties of `event` that this program writes (the others of an
/// existing `VEVENT` are kept as they are).
fn apply_event(v: &mut Component, event: &CalendarEvent, now_ms: i64) {
    if event.all_day {
        let end = if event.end_ms > event.start_ms {
            event.end_ms
        } else {
            event.start_ms + DAY_MS
        };
        v.set(Prop::new("DTSTART", &date_stamp(event.start_ms)).with_param("VALUE", "DATE"));
        v.set(Prop::new("DTEND", &date_stamp(end)).with_param("VALUE", "DATE"));
    } else {
        v.set(Prop::new("DTSTART", &utc_stamp(event.start_ms)));
        v.set(Prop::new(
            "DTEND",
            &utc_stamp(event.end_ms.max(event.start_ms)),
        ));
    }
    v.remove("DURATION");
    match &event.title {
        Some(t) => v.set(Prop::new("SUMMARY", &escape(t))),
        None => v.remove("SUMMARY"),
    }
    match &event.location {
        Some(l) => v.set(Prop::new("LOCATION", &escape(l))),
        None => v.remove("LOCATION"),
    }
    v.remove("X-MICROSOFT-CDO-BUSYSTATUS");
    match event.busy_status {
        BusyStatus::Free => {
            v.set(Prop::new("TRANSP", "TRANSPARENT"));
            v.remove("STATUS");
        }
        BusyStatus::Tentative => {
            v.set(Prop::new("TRANSP", "OPAQUE"));
            v.set(Prop::new("STATUS", "TENTATIVE"));
        }
        _ => {
            v.set(Prop::new("TRANSP", "OPAQUE"));
            v.remove("STATUS");
        }
    }
    match &event.origin_marker {
        Some(m) => v.set(Prop::new(ORIGIN_PROPERTY, &escape(m))),
        None => v.remove(ORIGIN_PROPERTY),
    }
    v.set(Prop::new("DTSTAMP", &utc_stamp(now_ms)));
    v.set(Prop::new("LAST-MODIFIED", &utc_stamp(now_ms)));
}

/// A UID that is one plain token: other characters (a line break would end the
/// property and start another one) become `-`.
fn safe_uid(uid: &str) -> String {
    let u: String = uid
        .chars()
        .take(100)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if u.is_empty() { "wc-event".into() } else { u }
}

/// A new object holding one `VEVENT` for `event`.
pub fn new_object(event: &CalendarEvent, uid: &str, now_ms: i64) -> String {
    let mut cal = Component::new("VCALENDAR");
    cal.props.push(Prop::new("VERSION", "2.0"));
    cal.props
        .push(Prop::new("PRODID", "-//Whinchat//Calendar//EN"));
    let mut v = Component::new("VEVENT");
    v.props.push(Prop::new("UID", &safe_uid(uid)));
    apply_event(&mut v, event, now_ms);
    cal.children.push(v);
    write(&Component {
        name: "ROOT".into(),
        props: Vec::new(),
        children: vec![cal],
    })
}

/// Why an existing object cannot be changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchError {
    /// The object has no event, or several (a series with overrides).
    NotOneEvent,
    /// The event repeats: its rule would not match the new times.
    Recurring,
}

/// `text` with its one `VEVENT` set to `event` (what else the object holds
/// stays), or why that is not possible.
pub fn patch_object(text: &str, event: &CalendarEvent, now_ms: i64) -> Result<String, PatchError> {
    let mut root = parse(text).map_err(|_| PatchError::NotOneEvent)?;
    let cal = root
        .children
        .iter_mut()
        .find(|c| c.name == "VCALENDAR")
        .ok_or(PatchError::NotOneEvent)?;
    let mut count = 0usize;
    for c in &mut cal.children {
        if c.name == "VEVENT" {
            count += 1;
        }
    }
    if count != 1 {
        return Err(PatchError::NotOneEvent);
    }
    let v = cal
        .children
        .iter_mut()
        .find(|c| c.name == "VEVENT")
        .ok_or(PatchError::NotOneEvent)?;
    if v.prop("RRULE").is_some() || v.prop("RDATE").is_some() || v.prop("RECURRENCE-ID").is_some() {
        return Err(PatchError::Recurring);
    }
    let seq = v
        .prop("SEQUENCE")
        .and_then(|p| p.value.trim().parse::<u32>().ok())
        .unwrap_or(0);
    apply_event(v, event, now_ms);
    v.set(Prop::new("SEQUENCE", &(seq.saturating_add(1)).to_string()));
    Ok(write(&root))
}

/// The property of the writer, for the tests and the fuzzer: what `new_object` writes
/// for `event` reads back as the same event (title, place and marker as the writer keeps
/// them, times to the second, an all-day event to the day) and as one event only. `Ok(())`
/// for an event the writer refuses (its time is out of range) or that is not canonical
/// (an all-day event whose times are not whole days).
#[cfg(any(test, fuzzing))]
pub fn roundtrip(event: &CalendarEvent) -> Result<(), String> {
    const LIMIT: i64 = 253_402_300_800_000;
    if !(0..LIMIT).contains(&event.start_ms) || !(0..LIMIT).contains(&event.end_ms) {
        return Ok(());
    }
    // The CalDAV writer refuses a longer title or place (calendar_caldav), and the reader cuts
    // one at MAX_TITLE: such an event is never written.
    let long = |t: &Option<String>| t.as_deref().is_some_and(|t| t.chars().count() > MAX_TITLE);
    if long(&event.title) || long(&event.location) {
        return Ok(());
    }
    if event.end_ms < event.start_ms
        || event.all_day
            && (event.start_ms % DAY_MS != 0
                || event.end_ms % DAY_MS != 0
                || event.end_ms <= event.start_ms)
    {
        return Ok(());
    }
    // What the writer keeps of a text: line breaks stay, other control characters go.
    let kept = |t: &str| -> Option<String> {
        let t: String = t
            .chars()
            .map(|c| {
                if matches!(c, '\u{2028}' | '\u{2029}') {
                    '\n'
                } else {
                    c
                }
            })
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect();
        (!t.is_empty()).then_some(t)
    };
    let text = new_object(event, "uid-1", 0);
    let root = parse(&text).map_err(|e| format!("does not parse: {e}"))?;
    let cal = root
        .children
        .iter()
        .find(|c| c.name == "VCALENDAR")
        .ok_or("no VCALENDAR")?;
    if cal.children.len() != 1 || cal.children[0].name != "VEVENT" {
        return Err(format!("not exactly one VEVENT: {text:?}"));
    }
    let found = events_in_range(
        &root,
        TimeRange {
            start_ms: 0,
            end_ms: LIMIT,
        },
    );
    let [one] = found.as_slice() else {
        return Err(format!("{} events: {text:?}", found.len()));
    };
    let got = &one.event;
    let second = |ms: i64| ms.div_euclid(1000) * 1000;
    let (start, end) = if event.all_day {
        (event.start_ms, event.end_ms)
    } else {
        (second(event.start_ms), second(event.end_ms))
    };
    let status = match event.busy_status {
        BusyStatus::Free | BusyStatus::Tentative => event.busy_status,
        _ => BusyStatus::Busy,
    };
    let want = |t: &Option<String>| t.as_deref().and_then(kept);
    // The marker is read trimmed, and not at all when it is empty or very long.
    let marker = want(&event.origin_marker)
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty() && m.len() < 256);
    let same = got.start_ms == start
        && got.end_ms == end
        && got.all_day == event.all_day
        && got.busy_status == status
        && got.title.as_deref().and_then(kept) == want(&event.title)
        && got.location.as_deref().and_then(kept) == want(&event.location)
        && got.origin_marker.as_deref().filter(|m| m.len() < 256) == marker.as_deref()
        && got.organizer.is_none();
    if same {
        Ok(())
    } else {
        Err(format!("{event:?} came back as {got:?}"))
    }
}

#[cfg(test)]
mod tests;
