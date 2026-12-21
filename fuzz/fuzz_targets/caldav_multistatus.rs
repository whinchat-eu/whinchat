#![no_main]
//! The WebDAV `multistatus` reader of the CalDAV calendar (XML, with no DTD
//! and no entity expansion).
use libfuzzer_sys::fuzz_target;
use whinchat_backend_selfhosted::fuzzing;

fuzz_target!(|data: &[u8]| {
    fuzzing::caldav_multistatus(data);
});
