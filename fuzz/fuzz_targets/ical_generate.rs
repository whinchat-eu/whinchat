#![no_main]
//! The writer of the CalDAV calendar objects: an event made from the input is written
//! and read back; the object holds that one event, as it was, and nothing else.
use libfuzzer_sys::fuzz_target;
use whinchat_backend_selfhosted::fuzzing;

fuzz_target!(|data: &[u8]| {
    fuzzing::ical_generate(data);
});
