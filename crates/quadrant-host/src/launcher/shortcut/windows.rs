use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use quadrant_core::Result;
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize, IPersistFile, STGM_READ,
        },
        UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink},
    },
    core::{HSTRING, Interface as _},
};

pub const KIND: &str = "lnk";

pub struct Shortcut {
    program: PathBuf,
    arguments: String,
}

/// The shell's part of COM on this thread, for as long as it is used.
struct Com(bool);

impl Com {
    fn start() -> Self {
        // SAFETY: undone below, on the same thread, if it worked.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: once for the one that worked.
            unsafe { CoUninitialize() };
        }
    }
}

impl Shortcut {
    pub fn new(_: &str, program: &Path, arguments: &[OsString]) -> Result<Self> {
        let arguments: Vec<_> = arguments.iter().map(|word| quoted(word)).collect();
        Ok(Self {
            program: program.to_path_buf(),
            arguments: arguments.join(" "),
        })
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        let _com = Com::start();
        // SAFETY: plain calls on an object of this thread, with strings that
        // outlive them.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(self.program.as_os_str()))?;
            link.SetArguments(&HSTRING::from(self.arguments.as_str()))?;
            if let Some(folder) = self.program.parent() {
                link.SetWorkingDirectory(&HSTRING::from(folder.as_os_str()))?;
            }
            let file: IPersistFile = link.cast()?;
            file.Save(&HSTRING::from(path.as_os_str()), true)?;
        }
        Ok(())
    }

    pub fn is_at(&self, path: &Path) -> bool {
        self.read(path).unwrap_or(false)
    }

    fn read(&self, path: &Path) -> Result<bool> {
        let _com = Com::start();
        let mut program = [0u16; 1024];
        let mut arguments = [0u16; 1024];
        // SAFETY: as above, and the buffers say how long they are.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let file: IPersistFile = link.cast()?;
            file.Load(&HSTRING::from(path.as_os_str()), STGM_READ)?;
            link.GetPath(
                &mut program,
                std::ptr::null_mut(),
                SLGP_RAWPATH.0.cast_unsigned(),
            )?;
            link.GetArguments(&mut arguments)?;
        }
        let text = |buffer: &[u16]| {
            let end = buffer.iter().position(|unit| *unit == 0);
            String::from_utf16_lossy(&buffer[..end.unwrap_or(buffer.len())])
        };
        Ok(
            text(&program).eq_ignore_ascii_case(&self.program.to_string_lossy())
                && text(&arguments) == self.arguments,
        )
    }
}

/// A word of a command line, as Rust's own programs read it.
fn quoted(word: &OsStr) -> String {
    let word = word.to_string_lossy();
    let mut quoted = String::from('"');
    let mut backslashes = 0;
    for character in word.chars() {
        match character {
            '\\' => backslashes += 1,
            '"' => {
                quoted.push_str(&"\\".repeat(backslashes + 1));
                backslashes = 0;
            }
            _ => backslashes = 0,
        }
        quoted.push(character);
    }
    quoted.push_str(&"\\".repeat(backslashes));
    quoted + "\""
}
