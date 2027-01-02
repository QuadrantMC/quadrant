//! Putting a verified release in place: over the running app. Each path
//! leaves the installed app running, or about to run, and expects the caller
//! to quit.

use std::{
    env,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context as _, Result, anyhow, ensure};

use super::Bundle;
use crate::app_paths::Launch;

/// How the running copy was installed, or `None` when it shouldn't update
/// itself: a build run from `target/`, or a package manager that owns its
/// updates. `package` is its Linux package's name.
pub fn detect(package: &str) -> Option<Bundle> {
    let exe = env::current_exe().ok()?;
    if cfg!(windows) {
        // The NSIS setup puts its uninstaller beside the exe.
        exe.with_file_name("uninstall.exe")
            .exists()
            .then_some(Bundle::Nsis)
    } else if cfg!(target_os = "macos") {
        app_bundle(&exe).map(|_| Bundle::App)
    } else if env::var_os("APPIMAGE").is_some() {
        Some(Bundle::AppImage)
    } else if Path::new(&format!("/var/lib/dpkg/info/{package}.list")).exists() {
        Some(Bundle::Deb)
    } else {
        let rpm = Command::new("rpm")
            .args(["-q", "--quiet", package])
            .stderr(Stdio::null())
            .status();
        rpm.is_ok_and(|status| status.success())
            .then_some(Bundle::Rpm)
    }
}

/// Installs `bytes`, the verified artifact for `bundle`, and starts it as
/// `launch`, with `args` except on Windows. `release` runs just before the
/// installed app can start, to let go of the single instance socket it is
/// going to claim. When it fails, nothing is started.
pub(super) fn install(
    bundle: Bundle,
    bytes: &[u8],
    launch: Launch,
    args: &[OsString],
    release: impl FnOnce() -> Result<()>,
) -> Result<()> {
    ensure!(!bytes.is_empty(), "the release is empty");
    // Before the install, which can unlink the running binary.
    let current = env::current_exe()?;
    match bundle {
        Bundle::Nsis => run_nsis(bytes, launch, release),
        Bundle::AppImage => {
            let current = PathBuf::from(env::var_os("APPIMAGE").context("APPIMAGE isn't set")?);
            write_appimage(&current, bytes)?;
            release()?;
            start(&current, launch, args)
        }
        Bundle::Deb | Bundle::Rpm => {
            install_package(bytes, bundle)?;
            release()?;
            start(&current, launch, args)
        }
        Bundle::App => {
            let current = app_bundle(&current).context("not running from an .app")?;
            replace_app(&current, bytes)?;
            release()?;
            // LaunchServices doesn't pass the environment on, so the new app
            // starts without the handoff marker; the release covers it, and
            // the login item's argument the tray.
            let mut command = Command::new("open");
            command.arg("-n").arg(&current).arg("--args").args(args);
            if launch == Launch::HandoffToTray {
                command.arg("--autostart");
            }
            let status = command.status()?;
            ensure!(status.success(), "couldn't start Quadrant ({status})");
            Ok(())
        }
    }
}

/// Runs the setup passively (`/P`); `/R` starts the installed app when it is
/// done, and `/UPDATE`, as from Tauri's updater, keeps the user's shortcuts
/// as they are. The setup closes the app if it is still running.
fn run_nsis(bytes: &[u8], launch: Launch, release: impl FnOnce() -> Result<()>) -> Result<()> {
    let setup = env::temp_dir().join(format!("quadrant-update-{}-setup.exe", std::process::id()));
    fs::write(&setup, bytes).with_context(|| format!("couldn't write {}", setup.display()))?;
    // Start-Process goes through ShellExecute, so a setup that needs
    // elevation asks for it instead of failing.
    let quoted = setup.display().to_string().replace('\'', "''");
    release()?;
    let mut command = Command::new("powershell.exe");
    // The setup hands its environment on to the app.
    launch.mark(&mut command);
    command.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        &format!("Start-Process -FilePath '{quoted}' -ArgumentList '/P','/R','/UPDATE'"),
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let status = command.status().context("couldn't start the setup")?;
    ensure!(status.success(), "couldn't start the setup ({status})");
    Ok(())
}

/// Writes an AppImage to `target` through a staged file, so a running one
/// is swapped rather than overwritten.
fn write_appimage(target: &Path, bytes: &[u8]) -> Result<()> {
    let staged = target.with_extension("update");
    fs::write(&staged, bytes).with_context(|| format!("couldn't write {}", staged.display()))?;
    make_executable(&staged)?;
    fs::rename(&staged, target).with_context(|| format!("couldn't write {}", target.display()))
}

/// Upgrades the system package through polkit.
fn install_package(bytes: &[u8], bundle: Bundle) -> Result<()> {
    // Going from preview back to stable can go down a version, which rpm,
    // unlike dpkg, refuses unless told.
    let (extension, install): (_, &[&str]) = match bundle {
        Bundle::Deb => ("deb", &["dpkg", "-i"]),
        _ => ("rpm", &["rpm", "-U", "--oldpackage"]),
    };
    let dir = private_temp_dir()?;
    let package = dir.join(format!("quadrant.{extension}"));
    fs::write(&package, bytes)?;
    let status = Command::new("pkexec").args(install).arg(&package).status();
    let _ = fs::remove_dir_all(&dir);
    let status = status.context("couldn't run pkexec")?;
    ensure!(status.success(), "the package manager failed ({status})");
    Ok(())
}

/// Unpacks an `.app.tar.gz` beside `target` and puts its `.app` there,
/// keeping the previous one until the new one is in place.
fn replace_app(target: &Path, bytes: &[u8]) -> Result<()> {
    let parent = target.parent().context("the .app has no parent folder")?;
    let staging = parent.join(format!(".quadrant-update-{}", std::process::id()));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging)?;
    let result = (|| {
        let archive = staging.join("update.app.tar.gz");
        fs::write(&archive, bytes)?;
        let status = Command::new("tar")
            .arg("-xzf")
            .arg(&archive)
            .arg("-C")
            .arg(&staging)
            .status()?;
        ensure!(status.success(), "couldn't unpack the update ({status})");
        let unpacked = fs::read_dir(&staging)?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .find(|path| path.extension().is_some_and(|ext| ext == "app"))
            .context("the update has no .app inside")?;
        let old = staging.join("previous.app");
        let had_one = target.exists();
        if had_one {
            fs::rename(target, &old)?;
        }
        if let Err(error) = fs::rename(&unpacked, target) {
            if had_one {
                fs::rename(&old, target)?;
            }
            return Err(error.into());
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&staging);
    result
}

/// The `.app` folder holding `exe`, as in `Foo.app/Contents/MacOS/foo`.
fn app_bundle(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .find(|path| path.extension().is_some_and(|ext| ext == "app"))
        .map(Path::to_path_buf)
}

fn start(program: &Path, launch: Launch, args: &[OsString]) -> Result<()> {
    launch
        .mark(&mut Command::new(program))
        .args(args)
        .spawn()
        .map(drop)
        .map_err(|error| anyhow!("couldn't start {}: {error}", program.display()))
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> Result<()> {
    Ok(())
}

/// A temp folder only this user can read, so nobody swaps the package
/// between writing it and installing it as root.
#[cfg(unix)]
fn private_temp_dir() -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt as _;
    let dir = env::temp_dir().join(format!("quadrant-update-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    Ok(dir)
}

#[cfg(not(unix))]
fn private_temp_dir() -> Result<PathBuf> {
    Ok(env::temp_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_app_bundle_of_its_binary() {
        let exe = Path::new("/Applications/Quadrant.app/Contents/MacOS/quadrant_next");
        assert_eq!(
            app_bundle(exe),
            Some(PathBuf::from("/Applications/Quadrant.app"))
        );
        assert_eq!(app_bundle(Path::new("/usr/bin/quadrant_next")), None);
    }

    #[test]
    fn a_build_in_target_doesnt_update_itself() {
        assert_eq!(detect("quadrant"), None);
    }

    #[test]
    fn write_appimage_leaves_an_executable_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("Quadrant.AppImage");
        fs::write(&target, b"old").unwrap();
        write_appimage(&target, b"new").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert!(!target.with_extension("update").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&target).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111);
        }
    }
}
