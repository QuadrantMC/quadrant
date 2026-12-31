//! `session.lock`, which Minecraft holds while a world is open. That is how a
//! game is noticed that another launcher started.

use std::{fs::File, io::ErrorKind, path::Path};

use crate::{Result, error::ErrorCode};

pub(super) const FILE: &str = "session.lock";

/// Keeps every game from opening the world while it is held.
pub(super) struct SessionLock(#[expect(dead_code)] Option<File>);

impl SessionLock {
    /// Fails with [`ErrorCode::WorldInUse`] while a game has the world.
    pub fn take(world: &Path) -> Result<Self> {
        // Nothing is written to it: old versions keep a time in it.
        let file = match File::options()
            .read(true)
            .write(true)
            .open(world.join(FILE))
        {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self(None)),
            Err(error) => return Err(error.into()),
        };
        if !try_lock(&file)? {
            return Err(ErrorCode::WorldInUse.into());
        }
        Ok(Self(Some(file)))
    }

    /// [`Self::take`] for a world that is only read, which also works where
    /// nobody may write, such as in a backup. No game can have it open there.
    pub fn take_to_read(world: &Path) -> Result<Self> {
        Self::take(world).or_else(|error| {
            let kind = error.downcast_ref().map(std::io::Error::kind);
            match kind {
                Some(ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem) => Ok(Self(None)),
                _ => Err(error),
            }
        })
    }
}

/// The kind of lock that Java takes, which `flock` knows nothing of.
#[cfg(unix)]
fn try_lock(file: &File) -> std::io::Result<bool> {
    use rustix::{fs::FlockOperation, io::Errno};

    match rustix::fs::fcntl_lock(file, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(true),
        Err(Errno::AGAIN | Errno::ACCESS) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[cfg(target_os = "windows")]
fn try_lock(file: &File) -> std::io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

/// A process that holds the lock as Minecraft does, because a lock of this
/// process never stands in its own way.
#[cfg(all(test, target_os = "linux"))]
pub(super) mod tests {
    use super::*;
    use std::{
        io::{BufRead as _, BufReader},
        process::{Child, Command, Stdio},
    };

    pub struct Holder(Child);

    impl Holder {
        pub fn of(world: &Path) -> Option<Self> {
            let script = "import fcntl,sys\nf=open(sys.argv[1],'r+')\nfcntl.lockf(f,fcntl.LOCK_EX)\nprint('held',flush=True)\nsys.stdin.read()";
            let mut child = Command::new("python3")
                .args(["-c", script])
                .arg(world.join(FILE))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .ok()?;
            let mut line = String::new();
            BufReader::new(child.stdout.take()?)
                .read_line(&mut line)
                .ok()?;
            assert_eq!(line, "held\n");
            Some(Self(child))
        }
    }

    impl Drop for Holder {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.wait();
        }
    }

    #[test]
    fn a_world_that_a_game_has_open_is_noticed() {
        let world = tempfile::tempdir().unwrap();
        SessionLock::take(world.path()).unwrap();
        assert!(!world.path().join(FILE).exists());
        std::fs::write(world.path().join(FILE), "\u{2603}").unwrap();
        SessionLock::take(world.path()).unwrap();
        let Some(holder) = Holder::of(world.path()) else {
            eprintln!("skipped: there is no python3 to hold the lock");
            return;
        };
        let error = SessionLock::take(world.path()).err().unwrap();
        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorWorldInUse"
        );
        drop(holder);
        SessionLock::take(world.path()).unwrap();
        let left = std::fs::read_to_string(world.path().join(FILE)).unwrap();
        assert_eq!(left, "\u{2603}");
    }
}
