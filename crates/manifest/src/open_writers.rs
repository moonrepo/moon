use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};
use tracing::{trace, warn};

/// How often to check if a file is still open for writing. A child process
/// typically calls `exec` within a fraction of this.
const POLL_INTERVAL: Duration = Duration::from_millis(1);

/// How long to wait in total, before leaving the remaining files as they are.
const MAX_WAIT: Duration = Duration::from_secs(5);

/// The signal to send when a lease is broken, which `libc` doesn't expose.
const F_SETSIG: libc::c_int = 10;

/// Wait until none of the files are open for writing, by any process.
///
/// Linux refuses to execute a file that's open for writing (`ETXTBSY`), and
/// closing our own handle is not enough. A child process that another thread
/// spawned in the meantime has a copy of the handle, and keeps it open until it
/// calls `exec`, which is the earliest that close-on-exec applies. Once we've
/// closed our handle no new copies can be made, so wait for the existing ones.
///
/// This never fails, as the files themselves have been written successfully.
pub fn wait_for_open_writers(paths: &[PathBuf]) {
    let start = Instant::now();

    for path in paths {
        let Ok(file) = File::open(path) else {
            continue;
        };

        while is_open_for_writing(&file) {
            if start.elapsed() >= MAX_WAIT {
                warn!(
                    file = ?path,
                    "File is still open for writing by another process, executing it may fail"
                );

                return;
            }

            trace!(file = ?path, "Waiting for another process to close the file");

            thread::sleep(POLL_INTERVAL);
        }
    }
}

/// Check if any process has the file open for writing, by attempting to take a
/// read lease, which the kernel only grants when there are no writers. That's
/// the same writer count that it checks when executing a file.
///
/// A file system without support for leases can't be checked, and reports that
/// the file isn't open.
fn is_open_for_writing(file: &File) -> bool {
    let fd = file.as_raw_fd();

    // SAFETY: The descriptor is valid while `file` is borrowed, and none of
    // these commands take a pointer.
    unsafe {
        // If the file is opened for writing while we hold the lease, we're sent
        // `SIGIO`, which terminates the process by default. `SIGURG` is ignored.
        libc::fcntl(fd, F_SETSIG, libc::SIGURG);

        if libc::fcntl(fd, libc::F_SETLEASE, libc::F_RDLCK) == 0 {
            libc::fcntl(fd, libc::F_SETLEASE, libc::F_UNLCK);

            return false;
        }
    }

    io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock
}
