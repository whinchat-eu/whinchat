use super::*;

fn ms(y: i64, m: i64, d: i64, h: i64, mi: i64) -> i64 {
    (days_from_civil(y, m, d) * DAY_S + h * 3600 + mi * 60) * 1000
}

fn wrap(events: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\n{events}END:VCALENDAR\r\n")
}

fn range(a: i64, b: i64) -> TimeRange {
    TimeRange {
        start_ms: a,
        end_ms: b,
    }
}

fn all(text: &str, r: TimeRange) -> Vec<Instance> {
    let root = parse(text).unwrap();
    let mut v = events_in_range(&root, r);
    v.sort_by_key(|i| i.event.start_ms);
    v
}

fn starts(text: &str, r: TimeRange) -> Vec<i64> {
    all(text, r).iter().map(|i| i.event.start_ms).collect()
}

const WIDE: TimeRange = TimeRange {
    start_ms: 0,
    end_ms: 4_000_000_000_000,
};

#[test]
fn civil_days_round_trip_and_weekdays() {
    for days in [-800_000, -1, 0, 1, 365, 10_957, 20_000, 2_900_000] {
        let (y, m, d) = civil_from_days(days);
        assert_eq!(days_from_civil(y, m, d), days);
    }
    assert_eq!(weekday(days_from_civil(1970, 1, 1)), 3); // Thursday
    assert_eq!(weekday(days_from_civil(2026, 12, 16)), 2); // Wednesday
    assert!(is_leap(2000) && !is_leap(1900) && is_leap(2024));
}

#[test]
fn a_simple_utc_event() {
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:a1\r\nDTSTART:20261216T090000Z\r\nDTEND:20261216T100000Z\r\nSUMMARY:Planning\\, part 1\r\nLOCATION:Room 4\r\nORGANIZER;CN=Demo Person:mailto:demo@example.invalid\r\nEND:VEVENT\r\n",
    );
    let v = all(&t, WIDE);
    assert_eq!(v.len(), 1);
    let e = &v[0].event;
    assert_eq!(e.start_ms, ms(2026, 12, 16, 9, 0));
    assert_eq!(e.end_ms, ms(2026, 12, 16, 10, 0));
    assert_eq!(e.title.as_deref(), Some("Planning, part 1"));
    assert_eq!(e.location.as_deref(), Some("Room 4"));
    assert_eq!(e.organizer.as_deref(), Some("Demo Person"));
    assert_eq!(e.busy_status, BusyStatus::Busy);
    assert!(!e.all_day && v[0].recurrence_ms.is_none());
    assert_eq!(v[0].uid, "a1");
}

#[test]
fn folded_lines_and_lf_only_line_ends() {
    let t = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:f\nDTSTART:20261216T090000Z\nSUMMARY:A very long\n  title that was\n\t folded\nEND:VEVENT\nEND:VCALENDAR\n";
    let v = all(t, WIDE);
    assert_eq!(
        v[0].event.title.as_deref(),
        Some("A very long title that was folded")
    );
}

#[test]
fn zone_names_iana_windows_path_and_vtimezone() {
    let ev = |tz: &str| {
        wrap(&format!(
            "BEGIN:VEVENT\r\nUID:z\r\nDTSTART;TZID={tz}:20261216T100000\r\nDTEND;TZID={tz}:20261216T110000\r\nEND:VEVENT\r\n"
        ))
    };
    let winter = ms(2026, 12, 16, 9, 0);
    assert_eq!(starts(&ev("Europe/Berlin"), WIDE), [winter]);
    assert_eq!(
        starts(&ev("/mozilla.org/20070129_1/Europe/Berlin"), WIDE),
        [winter]
    );
    assert_eq!(starts(&ev("W. Europe Standard Time"), WIDE), [winter]);
    assert_eq!(
        starts(&ev("America/New_York"), WIDE),
        [ms(2026, 12, 16, 15, 0)]
    );
    // Summer time.
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:z\r\nDTSTART;TZID=Europe/Berlin:20260701T100000\r\nEND:VEVENT\r\n",
    );
    assert_eq!(starts(&t, WIDE), [ms(2026, 7, 1, 8, 0)]);
    // A zone the file defines itself: its standard offset.
    let t = wrap(
        "BEGIN:VTIMEZONE\r\nTZID:Custom Zone\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0530\r\nTZOFFSETTO:+0530\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:z\r\nDTSTART;TZID=Custom Zone:20261216T100000\r\nEND:VEVENT\r\n",
    );
    assert_eq!(starts(&t, WIDE), [ms(2026, 12, 16, 4, 30)]);
    // An unknown zone reads as UTC; a floating time too.
    assert_eq!(starts(&ev("Nowhere/Land"), WIDE), [ms(2026, 12, 16, 10, 0)]);
    let t = wrap("BEGIN:VEVENT\r\nUID:z\r\nDTSTART:20261216T100000\r\nEND:VEVENT\r\n");
    assert_eq!(starts(&t, WIDE), [ms(2026, 12, 16, 10, 0)]);
    // A zone name is never a path.
    assert!(!valid_zone_name("../../etc/passwd"));
    assert!(!valid_zone_name("/etc/localtime"));
    assert!(valid_zone_name("America/Argentina/Buenos_Aires"));
    assert!(matches!(zone_for("../../etc/passwd", &[]), Zone::Utc));
}

#[test]
fn all_day_events_end_exclusive() {
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:d\r\nDTSTART;VALUE=DATE:20261224\r\nDTEND;VALUE=DATE:20261227\r\nSUMMARY:Holiday\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:e\r\nDTSTART;VALUE=DATE:20261230\r\nEND:VEVENT\r\n",
    );
    let v = all(&t, WIDE);
    assert_eq!(v.len(), 2);
    assert!(v[0].event.all_day);
    assert_eq!(v[0].event.start_ms, ms(2026, 12, 24, 0, 0));
    assert_eq!(v[0].event.end_ms, ms(2026, 12, 27, 0, 0));
    // No end: one day.
    assert_eq!(v[1].event.end_ms - v[1].event.start_ms, DAY_MS);
    // A range that starts at the end does not touch it.
    assert!(all(&t, range(ms(2026, 12, 27, 0, 0), ms(2026, 12, 29, 0, 0))).is_empty());
}

#[test]
fn duration_instead_of_end() {
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:d\r\nDTSTART:20261216T090000Z\r\nDURATION:PT1H30M\r\nEND:VEVENT\r\n",
    );
    let e = &all(&t, WIDE)[0].event;
    assert_eq!(e.end_ms - e.start_ms, 90 * 60_000);
    assert_eq!(parse_duration("P1W"), Some(7 * DAY_MS));
    assert_eq!(parse_duration("-PT15M"), Some(-15 * 60_000));
    assert_eq!(parse_duration("P1DT2H"), Some(DAY_MS + 7_200_000));
    assert_eq!(parse_duration("PT"), Some(0));
    assert_eq!(parse_duration("P1H"), None);
    assert_eq!(parse_duration("PT5"), None);
    assert_eq!(parse_duration("xyz"), None);
    assert_eq!(parse_duration("P99999999999999999999D"), None);
}

#[test]
fn cancelled_events_are_left_out_and_status_maps() {
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:c\r\nDTSTART:20261216T090000Z\r\nSTATUS:CANCELLED\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:t\r\nDTSTART:20261216T100000Z\r\nSTATUS:TENTATIVE\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:f\r\nDTSTART:20261216T110000Z\r\nTRANSP:TRANSPARENT\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:o\r\nDTSTART:20261216T120000Z\r\nX-MICROSOFT-CDO-BUSYSTATUS:OOF\r\nEND:VEVENT\r\n",
    );
    let v = all(&t, WIDE);
    let status: Vec<_> = v
        .iter()
        .map(|i| (i.uid.as_str(), i.event.busy_status))
        .collect();
    assert_eq!(
        status,
        [
            ("t", BusyStatus::Tentative),
            ("f", BusyStatus::Free),
            ("o", BusyStatus::OutOfOffice)
        ]
    );
}

#[test]
fn the_origin_marker_and_the_meeting_url_are_read() {
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261216T090000Z\r\nX-WHINCHAT-ORIGIN:wcb1.abc.def\r\nURL:https://meet.example.invalid/room\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:n\r\nDTSTART:20261216T100000Z\r\nURL:javascript:alert(1)\r\nEND:VEVENT\r\n",
    );
    let v = all(&t, WIDE);
    assert_eq!(v[0].event.origin_marker.as_deref(), Some("wcb1.abc.def"));
    assert_eq!(
        v[0].event.online_meeting_url.as_deref(),
        Some("https://meet.example.invalid/room")
    );
    assert_eq!(v[1].event.online_meeting_url, None);
    assert_eq!(v[1].event.origin_marker, None);
}

#[test]
fn events_outside_the_range_are_left_out() {
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261216T090000Z\r\nDTEND:20261216T100000Z\r\nEND:VEVENT\r\n",
    );
    assert_eq!(
        all(&t, range(ms(2026, 12, 16, 9, 59), ms(2026, 12, 17, 0, 0))).len(),
        1
    );
    assert!(all(&t, range(ms(2026, 12, 16, 10, 0), ms(2026, 12, 17, 0, 0))).is_empty());
    assert!(all(&t, range(ms(2026, 12, 15, 0, 0), ms(2026, 12, 16, 9, 0))).is_empty());
    // A zero-length event is in when its start is in.
    let z = wrap("BEGIN:VEVENT\r\nUID:z\r\nDTSTART:20261216T090000Z\r\nEND:VEVENT\r\n");
    assert_eq!(
        all(&z, range(ms(2026, 12, 16, 9, 0), ms(2026, 12, 16, 9, 1))).len(),
        1
    );
    assert!(all(&z, range(ms(2026, 12, 16, 9, 1), ms(2026, 12, 16, 10, 0))).is_empty());
}

#[test]
fn daily_weekly_monthly_yearly_rules() {
    let series = |rule: &str, start: &str| {
        wrap(&format!(
            "BEGIN:VEVENT\r\nUID:s\r\nDTSTART:{start}\r\nDTEND:{start}\r\nRRULE:{rule}\r\nEND:VEVENT\r\n"
        ))
    };
    // Daily, 3 times.
    let v = starts(&series("FREQ=DAILY;COUNT=3", "20261216T090000Z"), WIDE);
    assert_eq!(
        v,
        [
            ms(2026, 12, 16, 9, 0),
            ms(2026, 12, 17, 9, 0),
            ms(2026, 12, 18, 9, 0)
        ]
    );
    // Every other day until a date.
    let v = starts(
        &series(
            "FREQ=DAILY;INTERVAL=2;UNTIL=20261222T000000Z",
            "20261216T090000Z",
        ),
        WIDE,
    );
    assert_eq!(v.len(), 3);
    // Weekly on Monday and Wednesday, from a Wednesday: 2026-12-16.
    let v = starts(
        &series("FREQ=WEEKLY;BYDAY=MO,WE;COUNT=5", "20261216T090000Z"),
        WIDE,
    );
    assert_eq!(
        v,
        [
            ms(2026, 12, 16, 9, 0),
            ms(2026, 12, 21, 9, 0),
            ms(2026, 12, 23, 9, 0),
            ms(2026, 12, 28, 9, 0),
            ms(2026, 12, 30, 9, 0)
        ]
    );
    // Second Tuesday of the month.
    let v = starts(
        &series("FREQ=MONTHLY;BYDAY=2TU;COUNT=3", "20261208T090000Z"),
        WIDE,
    );
    assert_eq!(
        v,
        [
            ms(2026, 12, 8, 9, 0),
            ms(2027, 1, 12, 9, 0),
            ms(2027, 2, 9, 9, 0)
        ]
    );
    // Last day of the month.
    let v = starts(
        &series("FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=3", "20270131T090000Z"),
        WIDE,
    );
    assert_eq!(
        v,
        [
            ms(2027, 1, 31, 9, 0),
            ms(2027, 2, 28, 9, 0),
            ms(2027, 3, 31, 9, 0)
        ]
    );
    // The 31st skips short months.
    let v = starts(&series("FREQ=MONTHLY;COUNT=4", "20270131T090000Z"), WIDE);
    assert_eq!(
        v,
        [
            ms(2027, 1, 31, 9, 0),
            ms(2027, 3, 31, 9, 0),
            ms(2027, 5, 31, 9, 0),
            ms(2027, 7, 31, 9, 0)
        ]
    );
    // Yearly on a leap day.
    let v = starts(&series("FREQ=YEARLY;COUNT=3", "20240229T090000Z"), WIDE);
    assert_eq!(
        v,
        [
            ms(2024, 2, 29, 9, 0),
            ms(2028, 2, 29, 9, 0),
            ms(2032, 2, 29, 9, 0)
        ]
    );
    // Yearly in two months.
    let v = starts(
        &series("FREQ=YEARLY;BYMONTH=3,9;COUNT=3", "20260301T090000Z"),
        WIDE,
    );
    assert_eq!(
        v,
        [
            ms(2026, 3, 1, 9, 0),
            ms(2026, 9, 1, 9, 0),
            ms(2027, 3, 1, 9, 0)
        ]
    );
}

#[test]
fn a_series_is_cut_to_the_range_and_counted_from_its_start() {
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:s\r\nDTSTART:20200101T090000Z\r\nDTEND:20200101T093000Z\r\nRRULE:FREQ=DAILY;COUNT=3000\r\nEND:VEVENT\r\n",
    );
    let r = range(ms(2026, 12, 14, 0, 0), ms(2026, 12, 18, 0, 0));
    let v = all(&t, r);
    assert_eq!(v.len(), 4);
    assert_eq!(v[0].event.start_ms, ms(2026, 12, 14, 9, 0));
    assert_eq!(v[0].event.end_ms - v[0].event.start_ms, 30 * 60_000);
    assert_eq!(v[0].recurrence_ms, Some(v[0].event.start_ms));
    // COUNT ends before the range: nothing.
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:s\r\nDTSTART:20200101T090000Z\r\nRRULE:FREQ=DAILY;COUNT=10\r\nEND:VEVENT\r\n",
    );
    assert!(all(&t, r).is_empty());
}

#[test]
fn a_huge_or_endless_series_is_bounded() {
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:s\r\nDTSTART:20000101T090000Z\r\nDTEND:20000101T093000Z\r\nRRULE:FREQ=DAILY\r\nEND:VEVENT\r\n",
    );
    // Ten years of days: at most MAX_INSTANCES come back, in no more than the step bound.
    let v = all(&t, range(ms(2026, 1, 1, 0, 0), ms(2036, 1, 1, 0, 0)));
    assert!(v.len() <= MAX_INSTANCES && v.len() >= 1000);
    // A count that would run for ever.
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261216T090000Z\r\nRRULE:FREQ=YEARLY;INTERVAL=1000;COUNT=999999999\r\nEND:VEVENT\r\n",
    );
    assert!(all(&t, WIDE).len() <= 10);
    // A rule that selects nothing ends at the step bound.
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261216T090000Z\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=31;BYMONTH=2\r\nEND:VEVENT\r\n",
    );
    let _ = all(&t, WIDE);
}

#[test]
fn exdate_rdate_and_overrides() {
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261216T090000Z\r\nDTEND:20261216T100000Z\r\nRRULE:FREQ=DAILY;COUNT=4\r\nEXDATE:20261217T090000Z\r\nRDATE:20261230T090000Z\r\nSUMMARY:Series\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:s\r\nRECURRENCE-ID:20261218T090000Z\r\nDTSTART:20261218T140000Z\r\nDTEND:20261218T150000Z\r\nSUMMARY:Moved\r\nEND:VEVENT\r\n",
    );
    let v = all(&t, WIDE);
    let got: Vec<(i64, &str)> = v
        .iter()
        .map(|i| (i.event.start_ms, i.event.title.as_deref().unwrap_or("")))
        .collect();
    assert_eq!(
        got,
        [
            (ms(2026, 12, 16, 9, 0), "Series"),
            // 17th excluded, 18th replaced by the override
            (ms(2026, 12, 18, 14, 0), "Moved"),
            (ms(2026, 12, 19, 9, 0), "Series"),
            (ms(2026, 12, 30, 9, 0), "Series"),
        ]
    );
    // The override remembers which instance it replaced.
    assert_eq!(v[1].recurrence_ms, Some(ms(2026, 12, 18, 9, 0)));
    // A cancelled override removes the instance.
    let t = t.replace("SUMMARY:Moved", "SUMMARY:Moved\r\nSTATUS:CANCELLED");
    assert_eq!(all(&t, WIDE).len(), 3);
}

#[test]
fn a_weekly_series_keeps_its_wall_clock_time_over_a_clock_change() {
    // Mondays 10:00 in Berlin, across the end of summer time 2026-10-25.
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:s\r\nDTSTART;TZID=Europe/Berlin:20261019T100000\r\nDTEND;TZID=Europe/Berlin:20261019T110000\r\nRRULE:FREQ=WEEKLY;COUNT=3\r\nEND:VEVENT\r\n",
    );
    let v = starts(&t, WIDE);
    assert_eq!(
        v,
        [
            ms(2026, 10, 19, 8, 0),
            ms(2026, 10, 26, 9, 0),
            ms(2026, 11, 2, 9, 0)
        ]
    );
}

#[test]
fn a_rule_this_reader_cannot_expand_gives_the_first_event() {
    for rule in [
        "FREQ=HOURLY;COUNT=5",
        "FREQ=MONTHLY;BYSETPOS=1;BYDAY=MO",
        "FREQ=YEARLY;BYWEEKNO=20",
        "FREQ=DAILY;INTERVAL=0",
        "FREQ=DAILY;COUNT=0",
        "COUNT=3",
        "garbage",
    ] {
        let t = wrap(&format!(
            "BEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261216T090000Z\r\nRRULE:{rule}\r\nEND:VEVENT\r\n"
        ));
        assert_eq!(starts(&t, WIDE), [ms(2026, 12, 16, 9, 0)], "{rule}");
    }
}

#[test]
fn malformed_input_is_an_error_not_a_panic() {
    assert_eq!(parse("").unwrap_err(), ParseError::Empty);
    assert_eq!(parse("hello").unwrap_err(), ParseError::Empty);
    assert_eq!(
        parse("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nEND:VCALENDAR\r\n").unwrap_err(),
        ParseError::Mismatch
    );
    assert_eq!(
        parse("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n").unwrap_err(),
        ParseError::Unclosed
    );
    assert_eq!(
        parse("END:VCALENDAR\r\n").unwrap_err(),
        ParseError::Mismatch
    );
    let deep = "BEGIN:A\r\n".repeat(20);
    assert_eq!(parse(&deep).unwrap_err(), ParseError::TooDeep);
    assert_eq!(
        parse(&"x".repeat(MAX_TEXT + 1)).unwrap_err(),
        ParseError::TooLarge
    );
    let long = format!(
        "BEGIN:VCALENDAR\r\nX:{}\r\nEND:VCALENDAR\r\n",
        "a".repeat(MAX_LINE + 1)
    );
    assert_eq!(parse(&long).unwrap_err(), ParseError::LineTooLong);
    let many = "X:y\r\n".repeat(MAX_LINES + 1);
    assert_eq!(parse(&many).unwrap_err(), ParseError::TooManyLines);
    // Bad dates and times in an event: the event is left out.
    for bad in [
        "DTSTART:20261316T090000Z",
        "DTSTART:20260230T090000Z",
        "DTSTART:20261216T250000Z",
        "DTSTART:2026121",
        "DTSTART;VALUE=DATE:20261216T090000Z",
        "DTSTART:00000101",
        "DTSTART:\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
    ] {
        let t = wrap(&format!("BEGIN:VEVENT\r\nUID:b\r\n{bad}\r\nEND:VEVENT\r\n"));
        assert!(all(&t, WIDE).is_empty(), "{bad}");
    }
    // An end before the start has no length.
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:b\r\nDTSTART:20261216T100000Z\r\nDTEND:20261216T090000Z\r\nEND:VEVENT\r\n",
    );
    let e = &all(&t, WIDE)[0].event;
    assert_eq!(e.start_ms, e.end_ms);
}

#[test]
fn quoted_parameters_and_odd_lines_do_not_confuse_the_reader() {
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:q\r\nDTSTART:20261216T090000Z\r\nORGANIZER;CN=\"Doe; John: Jr\";X=1:mailto:j@example.invalid\r\nATTENDEE;CN=\"A,B\";PARTSTAT=ACCEPTED:mailto:a@example.invalid\r\nthis line has no colon\r\n;:\r\n:nameless\r\nSUMMARY:ok\r\nEND:VEVENT\r\n",
    );
    let e = &all(&t, WIDE)[0].event;
    assert_eq!(e.organizer.as_deref(), Some("Doe; John: Jr"));
    assert_eq!(e.title.as_deref(), Some("ok"));
}

#[test]
fn a_new_object_reads_back_and_is_folded() {
    let ev = CalendarEvent {
        title: Some("Busy; with, special\nchars and a very long title that needs folding over the seventy-five octet limit \u{e4}\u{f6}\u{fc}".into()),
        start_ms: ms(2026, 12, 16, 9, 0),
        end_ms: ms(2026, 12, 16, 10, 0),
        busy_status: BusyStatus::Tentative,
        location: Some("Room, 5".into()),
        origin_marker: Some("wcb1.aaaa.bbbb".into()),
        ..CalendarEvent::default()
    };
    let text = new_object(&ev, "uid-1", ms(2026, 12, 1, 0, 0));
    assert!(text.lines().all(|l| l.len() <= 75), "{text}");
    assert!(text.contains("X-WHINCHAT-ORIGIN:wcb1.aaaa.bbbb\r\n"));
    let v = all(&text, WIDE);
    assert_eq!(v.len(), 1);
    let e = &v[0].event;
    assert_eq!(e.title, ev.title.clone());
    assert_eq!((e.start_ms, e.end_ms), (ev.start_ms, ev.end_ms));
    assert_eq!(e.busy_status, BusyStatus::Tentative);
    assert_eq!(e.location, ev.location);
    assert_eq!(e.origin_marker, ev.origin_marker);
    assert_eq!(v[0].uid, "uid-1");
    // All-day.
    let day = CalendarEvent {
        title: Some("Day".into()),
        start_ms: ms(2026, 12, 24, 0, 0),
        end_ms: ms(2026, 12, 25, 0, 0),
        all_day: true,
        busy_status: BusyStatus::Free,
        ..CalendarEvent::default()
    };
    let text = new_object(&day, "uid-2", 0);
    assert!(text.contains("DTSTART;VALUE=DATE:20261224"));
    assert!(text.contains("TRANSP:TRANSPARENT"));
    let e = &all(&text, WIDE)[0].event;
    assert!(e.all_day && e.busy_status == BusyStatus::Free);
    assert_eq!((e.start_ms, e.end_ms), (day.start_ms, day.end_ms));
}

#[test]
fn text_escapes_round_trip() {
    for s in [
        "plain",
        "a,b;c\\d",
        "line\nbreak",
        "\\n literal",
        "",
        "tab\there",
        "\u{e4},\u{1f600}",
    ] {
        assert_eq!(unescape(&escape(s)), s);
    }
    // Control characters are dropped on writing.
    assert_eq!(escape("a\u{7}b\r"), "ab");
    assert_eq!(unescape("trailing\\"), "trailing\\");
}

#[test]
fn patching_keeps_what_the_event_does_not_carry() {
    let t = wrap(
        "BEGIN:VEVENT\r\nUID:p\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:20261216T090000Z\r\nDTEND:20261216T100000Z\r\nSUMMARY:Old\r\nATTENDEE;CN=A:mailto:a@example.invalid\r\nSEQUENCE:2\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\n",
    );
    let ev = CalendarEvent {
        title: Some("New".into()),
        start_ms: ms(2026, 12, 16, 11, 0),
        end_ms: ms(2026, 12, 16, 12, 0),
        origin_marker: None,
        ..CalendarEvent::default()
    };
    let out = patch_object(&t, &ev, ms(2026, 12, 2, 0, 0)).unwrap();
    assert!(out.contains("ATTENDEE;CN=A:mailto:a@example.invalid"));
    assert!(out.contains("BEGIN:VALARM"));
    assert!(out.contains("SEQUENCE:3"));
    assert!(out.contains("SUMMARY:New"));
    let e = &all(&out, WIDE)[0].event;
    assert_eq!(e.start_ms, ms(2026, 12, 16, 11, 0));
    // Recurring events and several events are refused.
    let rec = t.replace("SEQUENCE:2", "RRULE:FREQ=DAILY");
    assert_eq!(
        patch_object(&rec, &ev, 0).unwrap_err(),
        PatchError::Recurring
    );
    let two = t.replace(
        "END:VCALENDAR",
        "BEGIN:VEVENT\r\nUID:q\r\nDTSTART:20261216T090000Z\r\nEND:VEVENT\r\nEND:VCALENDAR",
    );
    assert_eq!(
        patch_object(&two, &ev, 0).unwrap_err(),
        PatchError::NotOneEvent
    );
    assert_eq!(
        patch_object("junk", &ev, 0).unwrap_err(),
        PatchError::NotOneEvent
    );
}

#[test]
fn nothing_panics_on_scrambled_input() {
    let base = wrap(
        "BEGIN:VEVENT\r\nUID:s\r\nDTSTART;TZID=Europe/Berlin:20261216T090000\r\nDTEND:20261216T100000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,-1FR;COUNT=7;UNTIL=20271231T000000Z\r\nEXDATE:20261221T090000Z\r\nRDATE;VALUE=DATE:20270101\r\nEND:VEVENT\r\n",
    );
    let bytes = base.as_bytes();
    let mut seed = 0x1234_5678_u64;
    for _ in 0..3000 {
        let mut b = bytes.to_vec();
        for _ in 0..=(seed % 6) {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let i = (seed >> 33) as usize % b.len();
            b[i] = (seed >> 17) as u8;
        }
        if let Ok(s) = std::str::from_utf8(&b)
            && let Ok(root) = parse(s)
        {
            let _ = events_in_range(&root, WIDE);
            let _ = write(&root);
        }
    }
}

#[test]
fn hostile_text_stays_inside_its_property() {
    let evil = "a\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:evil\r\n\u{2028}ATTENDEE:mailto:x@example.invalid;\\\n";
    let ev = CalendarEvent {
        title: Some(evil.into()),
        location: Some(evil.into()),
        origin_marker: Some(evil.into()),
        start_ms: ms(2026, 12, 16, 9, 0),
        end_ms: ms(2026, 12, 16, 10, 0),
        ..CalendarEvent::default()
    };
    let text = new_object(&ev, evil, 0);
    // Every line is a property of the one event, or its frame, or a fold.
    let root = parse(&text).unwrap();
    let v = &root.children[0].children;
    assert_eq!(v.len(), 1, "{text}");
    assert_eq!(
        v[0].prop("UID").unwrap().value,
        "a--END-VEVENT--BEGIN-VEVENT--UID-evil---ATTENDEE-mailto-x@example.invalid---"
    );
    assert!(v[0].prop("ATTENDEE").is_none() && v[0].prop("ORGANIZER").is_none());
    assert_eq!(v[0].children.len(), 0);
    assert_eq!(roundtrip(&ev), Ok(()));
    // A UID that is nothing becomes a fixed one.
    assert!(new_object(&ev, "", 0).contains("UID:wc-event\r\n"));
}

/// A small deterministic generator (xorshift).
struct Rng(u64);

impl Rng {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }

    /// Awkward text, or nothing.
    fn text(&mut self, max: usize) -> Option<String> {
        let alphabet: Vec<char> =
            "ab Z,;:\\\"=\r\n\t\u{0}\u{7}\u{85}\u{2028}\u{2029}\u{e4}\u{1f600}N\\n-.@"
                .chars()
                .collect();
        (self.next(4) > 0).then(|| {
            (0..self.next(max))
                .map(|_| alphabet[self.next(alphabet.len())])
                .collect()
        })
    }
}

#[test]
fn what_the_writer_writes_reads_back_as_the_same_event() {
    let mut r = Rng(0x2545_f491_4f6c_dd1d);
    for round in 0..500 {
        let all_day = r.next(3) == 0;
        let start = i64::try_from(r.next(200_000_000)).unwrap() * 10_000 + 86_400_000;
        let (start, end) = if all_day {
            let s = start / DAY_MS * DAY_MS;
            (s, s + DAY_MS * (1 + i64::try_from(r.next(5)).unwrap()))
        } else {
            (start, start + i64::try_from(r.next(100_000_000)).unwrap())
        };
        let ev = CalendarEvent {
            title: r.text(60),
            location: r.text(120),
            origin_marker: r.text(40),
            start_ms: start,
            end_ms: end,
            all_day,
            busy_status: [
                BusyStatus::Free,
                BusyStatus::Tentative,
                BusyStatus::Busy,
                BusyStatus::OutOfOffice,
                BusyStatus::Unknown,
            ][r.next(5)],
            ..CalendarEvent::default()
        };
        assert_eq!(roundtrip(&ev), Ok(()), "round {round}");
    }
}

#[test]
fn events_of_a_series_are_marked_recurring() {
    let one = wrap("BEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261216T090000Z\r\nEND:VEVENT\r\n");
    assert!(all(&one, WIDE).iter().all(|i| !i.event.recurring));
    let series = wrap(
        "BEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261216T090000Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\nEND:VEVENT\r\n",
    );
    let got = all(&series, WIDE);
    assert_eq!(got.len(), 3);
    assert!(got.iter().all(|i| i.event.recurring));
    // A rule the reader cannot expand still marks its first instance.
    let odd = wrap(
        "BEGIN:VEVENT\r\nUID:o\r\nDTSTART:20261216T090000Z\r\nRRULE:FREQ=SECONDLY\r\nEND:VEVENT\r\n",
    );
    assert!(all(&odd, WIDE).iter().all(|i| i.event.recurring));
}

/// A list property of `n` times a second apart from 2026-12-16 09:00 UTC, in
/// lines that stay below the line limit.
fn time_list(name: &str, n: i64) -> String {
    let base = ms(2026, 12, 16, 9, 0);
    let stamps: Vec<String> = (0..n).map(|i| utc_stamp(base + i * 1000)).collect();
    stamps
        .chunks(5000)
        .map(|c| format!("{name}:{}\r\n", c.join(",")))
        .collect()
}

#[test]
fn long_texts_and_many_instances_of_one_resource_are_bounded() {
    let long = "x".repeat(100_000);
    let master = |uid: &str| {
        format!(
            "BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20261216T090000Z\r\nDTEND:20261216T091000Z\r\nSUMMARY:{long}\r\nLOCATION:{long}\r\nORGANIZER;CN={long}:mailto:a@example.invalid\r\n{}END:VEVENT\r\n",
            time_list("RDATE", 2000)
        )
    };
    let day = range(ms(2026, 12, 16, 0, 0), ms(2026, 12, 17, 0, 0));
    // The texts of every instance are cut to what an event may carry.
    let v = all(&wrap(&master("one")), day);
    assert_eq!(v.len(), MAX_INSTANCES);
    for i in &v {
        let e = &i.event;
        for t in [&e.title, &e.location, &e.organizer] {
            assert_eq!(t.as_deref().map(|t| t.chars().count()), Some(MAX_TITLE));
        }
    }
    // Several series in one resource share one budget.
    let many: String = (0..10).map(|i| master(&format!("s{i}"))).collect();
    assert!(all(&wrap(&many), day).len() <= MAX_INSTANCES);
}

#[test]
fn a_long_uid_is_not_copied_whole_into_every_instance() {
    let uid = "u".repeat(100_000);
    let t = wrap(&format!(
        "BEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20261216T090000Z\r\nDTEND:20261216T091000Z\r\nRRULE:FREQ=DAILY;COUNT=50\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nRECURRENCE-ID:20261218T090000Z\r\nDTSTART:20261218T140000Z\r\nDTEND:20261218T150000Z\r\nSUMMARY:Moved\r\nEND:VEVENT\r\n"
    ));
    let v = all(&t, WIDE);
    assert_eq!(v.len(), 50);
    assert!(v.iter().all(|i| i.uid.chars().count() <= MAX_TITLE));
    // The override still finds its series.
    assert_eq!(
        v.iter()
            .filter(|i| i.event.title.as_deref() == Some("Moved"))
            .count(),
        1
    );
}

#[test]
fn many_excluded_dates_are_cheap() {
    let t = wrap(&format!(
        "BEGIN:VEVENT\r\nUID:x\r\nDTSTART:20261216T090000Z\r\nDTEND:20261216T090001Z\r\n{}{}END:VEVENT\r\n",
        time_list("RDATE", 40_000),
        time_list("EXDATE", 40_000)
    ));
    let root = parse(&t).unwrap();
    let r = range(ms(2026, 12, 16, 0, 0), ms(2026, 12, 18, 0, 0));
    let started = std::time::Instant::now();
    assert!(events_in_range(&root, r).is_empty());
    assert!(started.elapsed() < std::time::Duration::from_secs(1));
}

#[test]
fn an_endless_duration_does_not_overflow() {
    // About i64::MAX milliseconds: the end would wrap round.
    for rule in [
        "",
        "RRULE:FREQ=DAILY;COUNT=3\r\n",
        "RDATE:20261217T090000Z\r\n",
    ] {
        let t = wrap(&format!(
            "BEGIN:VEVENT\r\nUID:d\r\nDTSTART:20261216T090000Z\r\nDURATION:P106751991167D\r\n{rule}END:VEVENT\r\nBEGIN:VEVENT\r\nUID:d\r\nRECURRENCE-ID:20261218T090000Z\r\nDTSTART:20261218T100000Z\r\nDURATION:P106751991167D\r\nEND:VEVENT\r\n"
        ));
        let v = all(&t, WIDE);
        assert!(!v.is_empty());
        assert!(v.iter().all(|i| i.event.end_ms >= i.event.start_ms));
    }
}

#[test]
fn the_round_trip_leaves_out_a_title_the_writer_refuses() {
    // Found by the fuzzer: the reader cuts a title at MAX_TITLE, and the CalDAV writer refuses
    // a longer one, so the property holds only up to that length.
    let mut ev = CalendarEvent {
        start_ms: 1_700_000_000_000,
        end_ms: 1_700_003_600_000,
        title: Some("\u{fffd}".repeat(MAX_TITLE)),
        ..CalendarEvent::default()
    };
    assert_eq!(roundtrip(&ev), Ok(()));
    ev.title = Some("\u{fffd}".repeat(MAX_TITLE + 1));
    assert_eq!(roundtrip(&ev), Ok(()));
    ev.title = None;
    ev.location = Some("x".repeat(MAX_TITLE + 1));
    assert_eq!(roundtrip(&ev), Ok(()));
}
