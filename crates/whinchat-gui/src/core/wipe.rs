//! Deleting everything Whinchat stored locally. Only inside the roots that
//! were handed in; a path outside makes the whole call fail before anything is
//! deleted.

use std::path::{Component, Path, PathBuf};

#[derive(Debug, PartialEq, Eq)]
pub enum WipeError {
    /// The path is not strictly inside one of the roots (or has `..`).
    OutsideRoots(PathBuf),
    Io(String),
}

/// Resolves symlinks of the longest existing prefix, so a link inside a root
/// that points out of it is seen for what it is.
fn resolve(path: &Path) -> PathBuf {
    // A link itself is judged by where it lies, not by where it points.
    if path.is_symlink()
        && let (Some(parent), Some(name)) = (path.parent(), path.file_name())
    {
        return resolve(parent).join(name);
    }
    let mut existing = path.to_path_buf();
    let mut rest = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name().map(ToOwned::to_owned) else {
            break;
        };
        rest.push(name);
        if !existing.pop() {
            break;
        }
    }
    let mut base = existing.canonicalize().unwrap_or(existing);
    base.extend(rest.iter().rev());
    base
}

fn inside(root: &Path, path: &Path) -> bool {
    path.starts_with(root) && path != root
}

fn checked(roots: &[PathBuf], path: &Path) -> Result<PathBuf, WipeError> {
    let bad = || WipeError::OutsideRoots(path.to_path_buf());
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(bad());
    }
    let resolved = resolve(path);
    let ok = roots
        .iter()
        .filter(|r| r.is_absolute())
        .any(|r| inside(r, path) && inside(&resolve(r), &resolved));
    ok.then_some(resolved).ok_or_else(bad)
}

/// Whether every path is strictly inside a root; nothing is touched.
pub fn validate(roots: &[PathBuf], paths: &[PathBuf]) -> Result<(), WipeError> {
    paths.iter().try_for_each(|p| checked(roots, p).map(|_| ()))
}

/// Deletes every file or directory in `paths` (missing ones are fine). Fails
/// without deleting anything when one is not strictly inside a root.
pub fn remove_all(roots: &[PathBuf], paths: &[PathBuf]) -> Result<(), WipeError> {
    let checked: Vec<PathBuf> = paths
        .iter()
        .map(|p| checked(roots, p))
        .collect::<Result<_, _>>()?;
    let mut first_error = None;
    for (given, real) in paths.iter().zip(&checked) {
        // A symlink itself is removed, not what it points to.
        let target = if given.is_symlink() { given } else { real };
        let result = match std::fs::symlink_metadata(target) {
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(target),
            Ok(_) => std::fs::remove_file(target),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        if let Err(e) = result {
            first_error.get_or_insert_with(|| WipeError::Io(e.kind().to_string()));
        }
    }
    first_error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::settings::temp_dir;

    #[test]
    fn deletes_files_and_directories_inside_the_roots() {
        let root = temp_dir("wipe-ok");
        let (f, d) = (root.join("a.json"), root.join("profile"));
        std::fs::write(&f, "x").unwrap();
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("sub").join("t"), "x").unwrap();
        let missing = root.join("missing");
        remove_all(
            std::slice::from_ref(&root),
            &[f.clone(), d.clone(), missing],
        )
        .unwrap();
        assert!(!f.exists() && !d.exists() && root.exists());
    }

    #[test]
    fn a_path_outside_the_roots_fails_before_anything_is_deleted() {
        let root = temp_dir("wipe-outside-root");
        let other = temp_dir("wipe-outside-other");
        let inside_file = root.join("a");
        let outside_file = other.join("b");
        std::fs::write(&inside_file, "x").unwrap();
        std::fs::write(&outside_file, "x").unwrap();
        let err = remove_all(
            std::slice::from_ref(&root),
            &[inside_file.clone(), outside_file.clone()],
        )
        .unwrap_err();
        assert_eq!(err, WipeError::OutsideRoots(outside_file.clone()));
        assert!(inside_file.exists() && outside_file.exists());
    }

    #[test]
    fn the_root_itself_parent_references_and_relative_paths_are_refused() {
        let tmp = temp_dir("wipe-special");
        let root = tmp.to_path_buf();
        let r = std::slice::from_ref(&root);
        assert!(remove_all(r, std::slice::from_ref(&root)).is_err());
        assert!(remove_all(r, &[root.join("..").join("x")]).is_err());
        assert!(remove_all(r, &[PathBuf::from("relative")]).is_err());
        assert!(remove_all(&[], &[root.join("x")]).is_err());
        assert!(remove_all(&[PathBuf::from("rel")], &[root.join("x")]).is_err());
        assert!(root.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_leaves_the_root_is_refused_and_its_target_survives() {
        let root = temp_dir("wipe-link-root");
        let other = temp_dir("wipe-link-other");
        std::fs::write(other.join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(&other, root.join("link")).unwrap();
        let err = remove_all(
            std::slice::from_ref(&root),
            &[root.join("link").join("secret")],
        );
        assert!(err.is_err());
        assert!(other.join("secret").exists());
        // The link itself may go.
        remove_all(std::slice::from_ref(&root), &[root.join("link")]).unwrap();
        assert!(other.join("secret").exists() && !root.join("link").exists());
    }
}
