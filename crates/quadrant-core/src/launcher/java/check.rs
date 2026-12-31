//! Whether a Java that the user picked works.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context as _, anyhow};

use super::{Java, leftovers::forget_leftovers, major_of};
use crate::{
    Result,
    error::ErrorCode,
    launcher::platform::{Arch, Platform},
};

/// Long enough for a computer that just started.
const PATIENCE: Duration = Duration::from_secs(30);

/// Starts the Java at `path`, which is its program or its folder, and lets it
/// say what it is. It runs what is there, so only ask for a path that the user
/// typed or picked on this computer.
pub async fn check(path: &Path) -> Result<Java> {
    let program = program_at(path);
    ask(&program)
        .await
        .with_context(|| format!("{} is no Java that works", program.display()))
        .context(ErrorCode::JavaUnusable)
}

/// The program of the Java at `path`, which is that or its folder.
pub fn program_at(path: &Path) -> PathBuf {
    let name = Platform::current().os.java_program();
    if path.is_dir() {
        return [path.to_path_buf(), path.join("Contents").join("Home")]
            .into_iter()
            .map(|home| home.join("bin").join(name))
            .find(|program| program.is_file())
            .unwrap_or_else(|| path.join("bin").join(name));
    }
    // The one without a console tells nothing, the other one beside it does.
    let is_silent = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("javaw.exe"));
    let talking = path.with_file_name(name);
    if is_silent && talking.is_file() {
        return talking;
    }
    path.to_path_buf()
}

async fn ask(program: &Path) -> Result<Java> {
    if !program.is_absolute() {
        return Err(anyhow!("the path isn't complete"));
    }
    let mut command = tokio::process::Command::new(program);
    forget_leftovers(command.as_std_mut());
    command
        .args(["-XshowSettings:properties", "-version"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let output = tokio::time::timeout(PATIENCE, command.output())
        .await
        .context("it doesn't answer")??;
    if !output.status.success() {
        return Err(anyhow!("it ended with {}", output.status));
    }
    read_answer(program, &String::from_utf8_lossy(&output.stderr))
        .ok_or_else(|| anyhow!("it doesn't say its version"))
}

fn read_answer(program: &Path, answer: &str) -> Option<Java> {
    let property = |wanted: &str| {
        answer.lines().find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == wanted).then(|| value.trim().to_string())
        })
    };
    let version = property("java.version")?;
    Some(Java {
        program: program.to_path_buf(),
        major: major_of(&version)?,
        version,
        vendor: property("java.vendor"),
        arch: property("os.arch").and_then(|arch| Arch::parse(&arch)),
        managed: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_says_what_java_it_is() {
        let answer = "Picked up _JAVA_OPTIONS: -Dx=y\nProperty settings:\n    java.vendor = Eclipse Adoptium\n    java.version = 1.8.0_442\n    os.arch = amd64\n\nopenjdk version \"1.8.0_442\"\n";
        let java = read_answer(Path::new("/java"), answer).unwrap();
        assert_eq!((java.major, java.arch), (8, Some(Arch::X64)));
        assert_eq!(java.vendor.as_deref(), Some("Eclipse Adoptium"));
        assert!(read_answer(Path::new("/java"), "hello").is_none());
    }

    #[tokio::test]
    async fn what_is_no_java_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("java");
        std::fs::write(&file, "text").unwrap();
        for path in [&file, dir.path(), Path::new("java"), Path::new("")] {
            let error = crate::error::user_facing(check(path).await.unwrap_err());
            assert_eq!(error.to_string(), "errorJavaUnusable", "{path:?}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_folder_stands_for_the_program_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("bin").join("java");
        std::fs::create_dir(dir.path().join("bin")).unwrap();
        std::fs::write(&program, "#!/bin/sh\necho ' java.version = 21.0.5' >&2\n").unwrap();
        crate::launcher::files::make_executable(&program).unwrap();
        let java = check(dir.path()).await.unwrap();
        assert_eq!((java.program, java.major), (program, 21));
    }
}
