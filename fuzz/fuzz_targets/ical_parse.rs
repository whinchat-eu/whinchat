#![no_main]
//! The iCalendar reader of the CalDAV calendar: the object parser, the
//! recurrence expansion and the writer.
use libfuzzer_sys::fuzz_target;
use whinchat_backend_selfhosted::fuzzing;

fuzz_target!(|data: &[u8]| {
    fuzzing::ical_parse(data);
});
