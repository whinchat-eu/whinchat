// SPDX-FileCopyrightText: Copyright the OST contributors
// SPDX-License-Identifier: MIT

/// No code of the crate turns certificate or host name checks off: the
/// switches of reqwest and rustls that do it appear nowhere in the sources
/// (the needles are spelled in pieces so this file doesn't match itself).
#[test]
fn no_code_turns_certificate_checks_off() {
    let needles = [
        ["danger", "_accept"].concat(),
        ["accept", "_invalid"].concat(),
        ["No", "Verify"].concat(),
        ["dangerous", "()"].concat(),
        ["with_custom_certificate", "_verifier"].concat(),
        ["verify", "_hostname(false"].concat(),
    ];
    let mut stack = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
    let mut files = 0;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files += 1;
                let text = std::fs::read_to_string(&path).unwrap();
                for n in &needles {
                    assert!(!text.contains(n.as_str()), "{} in {}", n, path.display());
                }
            }
        }
    }
    assert!(files > 50);
}
