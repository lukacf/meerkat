//! The tool can see a different path on another OS. Project only the host's
//! explicit mount mapping, never use these display paths for host-side I/O.
use super::FileError;
use serde::Deserialize;
use std::path::{Component, PathBuf};

#[derive(Deserialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum ToolRoot {
    Native(PathBuf),
    Windows { windows: String },
    Posix { posix: String },
}

impl ToolRoot {
    pub(super) fn validate(&self) -> Result<(), FileError> {
        let valid = match self {
            Self::Native(path) => {
                path.is_absolute()
                    && !path.components().any(|c| c == Component::ParentDir)
                    && path
                        .to_str()
                        .is_some_and(|p| !p.chars().any(char::is_control))
            }
            Self::Windows { windows } => {
                matches!(windows.as_bytes(), [drive,b':',b'\\',..] if drive.is_ascii_alphabetic())
                    && windows[3..]
                        .split_terminator('\\')
                        .all(|part| windows_leaf(part).is_ok())
            }
            Self::Posix { posix } => posix.strip_prefix('/').is_some_and(|path| {
                path.split_terminator('/').all(|part| {
                    !matches!(part, "" | "." | "..") && !part.chars().any(char::is_control)
                })
            }),
        };
        if valid {
            Ok(())
        } else {
            Err(FileError::Denied)
        }
    }

    /// Appended segments are generated portable names. The source display
    /// name and user-supplied result names never enter this projection.
    pub(super) fn project(&self, folder: &str, input: &str, filename: &str) -> (String, String) {
        let (base, sep) = match self {
            Self::Native(path) => {
                let output = path.join(folder);
                let file = output.join(input).join(filename);
                return (output.display().to_string(), file.display().to_string());
            }
            Self::Windows { windows } => (windows, '\\'),
            Self::Posix { posix } => (posix, '/'),
        };
        let output = format!("{}{sep}{folder}", base.trim_end_matches(sep));
        let file = format!("{output}{sep}{input}{sep}{filename}");
        (output, file)
    }
}

// Exclude DOS device names, streams, drive-relative names, and Win32's
// trailing dot/space aliases before passing a component to the OS.
pub(super) fn windows_leaf(name: &str) -> Result<&str, FileError> {
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
        || matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|digits| {
                matches!(
                    digits,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
    {
        return Err(FileError::Denied);
    }
    Ok(name)
}
