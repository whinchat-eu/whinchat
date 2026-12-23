//! The one place that touches a raw file descriptor: taking over the
//! connection a supervisor inherited to a host process.

use std::io;
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;

/// Takes over the inherited socket `fd`.
///
/// The supervisor creates a socket pair and passes one end as an inherited
/// descriptor (`--fd <n>`); there is no socket path in the file system.
///
/// # Safety
/// `fd` must be an open descriptor this process owns and nothing else uses
/// or closes (the host calls this once, at start, with the number the
/// supervisor gave it). The function rejects numbers below 3 (the standard
/// streams) and descriptors that are not sockets, but cannot know who else
/// holds the number.
///
/// # Errors
/// `InvalidInput` for a bad number, or the error of the descriptor check.
pub unsafe fn stream_from_inherited_fd(fd: i32) -> io::Result<UnixStream> {
    if fd < 3 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not an inherited descriptor",
        ));
    }
    // SAFETY: `stat` is plain old data, for which all zero bytes are a valid value.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fstat` only reads the descriptor and writes into `stat`, a local of the right
    // type; a bad number gives EBADF.
    if unsafe { libc::fstat(fd, &raw mut stat) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if stat.st_mode & libc::S_IFMT != libc::S_IFSOCK {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the descriptor is not a socket",
        ));
    }
    // SAFETY: the caller guarantees ownership (see above).
    let stream = unsafe { UnixStream::from_raw_fd(fd) };
    stream.set_nonblocking(true)?;
    Ok(stream)
}
