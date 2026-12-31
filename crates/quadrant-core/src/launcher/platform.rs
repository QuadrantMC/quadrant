//! The computer the game runs on, in the words of Mojang's files.

use std::sync::OnceLock;

/// An operating system the game runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Os {
    Linux,
    MacOs,
    Windows,
}

impl Os {
    /// Its name in a version file.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::MacOs => "osx",
            Self::Windows => "windows",
        }
    }

    /// The `java` program's file name.
    pub const fn java_program(self) -> &'static str {
        match self {
            Self::Windows => "java.exe",
            _ => "java",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Arch {
    X86,
    X64,
    Arm,
    Arm64,
}

impl Arch {
    /// Reads any of the names that Java, Maven classifiers and Rust have for
    /// one.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "x86" | "i386" | "i486" | "i586" | "i686" | "x86_32" | "x32" => Self::X86,
            "x64" | "x86_64" | "x86-64" | "amd64" => Self::X64,
            "arm" | "arm32" | "aarch32" | "aarch_32" => Self::Arm,
            "arm64" | "aarch64" | "aarch_64" => Self::Arm64,
            _ => return None,
        })
    }

    /// Its name in the `arch` of a rule. Mojang only ever asks for `x86`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::X86 => "x86",
            Self::X64 => "x64",
            Self::Arm => "arm",
            Self::Arm64 => "arm64",
        }
    }

    /// What `${arch}` in the name of a natives jar becomes.
    pub const fn bits(self) -> &'static str {
        match self {
            Self::X86 | Self::Arm => "32",
            Self::X64 | Self::Arm64 => "64",
        }
    }
}

/// A system and the processor its programs are built for. A computer with an
/// ARM processor also runs programs for x64 on macOS and Windows, so the
/// platform of a Minecraft version may differ from the computer's:
/// [`library::platform_for`](super::library::platform_for) decides it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    pub os: Os,
    pub arch: Arch,
    /// The system's version, as `10.0.22631` or `15.1`.
    pub os_version: String,
}

impl Platform {
    /// This computer, as the build of Quadrant that runs sees it.
    pub fn current() -> &'static Self {
        static CURRENT: OnceLock<Platform> = OnceLock::new();
        CURRENT.get_or_init(|| Self {
            os: if cfg!(target_os = "windows") {
                Os::Windows
            } else if cfg!(target_os = "macos") {
                Os::MacOs
            } else {
                Os::Linux
            },
            arch: Arch::parse(std::env::consts::ARCH).unwrap_or(Arch::X64),
            os_version: os_version().unwrap_or_default(),
        })
    }

    pub fn with_arch(&self, arch: Arch) -> Self {
        Self {
            arch,
            ..self.clone()
        }
    }

    /// Whether programs for x64 run here although the processor is another.
    pub(super) fn emulates_x64(&self) -> bool {
        self.arch == Arch::Arm64 && self.os != Os::Linux
    }
}

fn os_version() -> Option<String> {
    if cfg!(target_os = "windows") {
        // The build number is what rules compare, and Windows 11 still calls
        // itself 10.0. gpui needs Windows 10 anyway.
        sysinfo::System::kernel_version().map(|build| format!("10.0.{build}"))
    } else {
        sysinfo::System::os_version()
    }
}

/// This computer's memory in MB, or `None` where the system doesn't say.
pub fn total_memory() -> Option<u64> {
    static TOTAL: OnceLock<Option<u64>> = OnceLock::new();
    *TOTAL.get_or_init(|| {
        let mut system = sysinfo::System::new();
        system.refresh_memory();
        Some(system.total_memory() / (1024 * 1024)).filter(|megabytes| *megabytes > 0)
    })
}

/// The room on the drive that `path` is on, or `None` where the system doesn't
/// say.
pub fn free_space(path: &std::path::Path) -> Option<u64> {
    let path = path.canonicalize().ok()?;
    // Windows puts `\\?\` before a real path, and not before a drive.
    let text = path.to_string_lossy();
    let path = std::path::Path::new(text.strip_prefix(r"\\?\").unwrap_or(&text));
    let disks = sysinfo::Disks::new_with_refreshed_list();
    disks
        .iter()
        .filter(|disk| path.starts_with(disk.mount_point()))
        .max_by_key(|disk| disk.mount_point().components().count())
        .map(sysinfo::Disk::available_space)
}

/// The most memory in MB that an instance gets while nobody chose, for a
/// version that doesn't bring its own idea: a quarter of the computer's, but
/// enough to start and no more than most modpacks can use.
pub fn suggested_memory(total: Option<u64>) -> u64 {
    let total = total.unwrap_or(8 * 1024);
    // Half of a very small computer's, so that the system still runs.
    (total / 4).clamp(2048, 8192).min((total / 2).max(512))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computer_is_known() {
        assert!(Arch::parse(Platform::current().arch.name()).is_some());
        assert!(!Platform::current().os_version.is_empty());
        assert!(total_memory().unwrap() > 256);
    }

    #[test]
    fn the_suggested_memory_suits_the_computer() {
        for (total, suggested) in [
            (Some(2048), 1024),
            (Some(4096), 2048),
            (Some(16 * 1024), 4096),
            (Some(64 * 1024), 8192),
            (None, 2048),
        ] {
            assert_eq!(suggested_memory(total), suggested, "{total:?}");
        }
    }
}
