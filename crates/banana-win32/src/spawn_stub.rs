//! Non-Windows placeholder for the spawn that starts a helper inside a job.

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::Path;

use crate::KillOnCloseJob;

/// Non-Windows placeholder for the process-wide spawn lock.
#[derive(Debug)]
pub struct SpawnGuard;

/// Empty on purpose: shared code ends the guard early with `drop`, as Windows needs, and clippy refuses that for a type
/// without `Drop`.
impl Drop for SpawnGuard {
    fn drop(&mut self) {}
}

/// Nothing is serialised off Windows: there are no inheritable pipe ends to protect.
pub fn spawn_guard() -> SpawnGuard {
    SpawnGuard
}

/// What to start. Same shape as on Windows.
#[derive(Clone, Debug)]
pub struct SpawnRequest<'a> {
    pub exe: &'a Path,
    pub args: &'a [OsString],
    pub env: &'a [(OsString, OsString)],
}

/// A started process and the parent's ends of its pipes. Never constructed off Windows.
#[derive(Debug)]
pub struct SpawnedProcess {
    pub process: ChildProcess,
    pub stdin: File,
    pub stdout: File,
    pub stderr: File,
}

/// Never constructed off Windows.
#[derive(Debug)]
pub struct ChildProcess;

impl ChildProcess {
    pub fn id(&self) -> u32 {
        0
    }

    pub fn try_wait(&mut self) -> io::Result<Option<i32>> {
        Err(unsupported())
    }

    pub fn wait(&mut self) -> io::Result<i32> {
        Err(unsupported())
    }

    pub fn kill(&mut self) -> io::Result<()> {
        Err(unsupported())
    }
}

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "starting a helper in a job exists only on Windows",
    )
}

pub fn spawn_in_job(
    _job: &KillOnCloseJob,
    _request: &SpawnRequest<'_>,
) -> io::Result<SpawnedProcess> {
    Err(unsupported())
}
