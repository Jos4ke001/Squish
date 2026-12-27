use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

/// Hide the console window when spawning a child process from a GUI app.
/// The child is still attached to our pipes, so progress and errors work normally.
#[cfg(windows)]
pub fn hide_console(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub fn hide_console(_command: &mut Command) {}

/// Resolve `ffmpeg`: `SQUISH_FFMPEG` override, then beside squish.exe, then PATH.
pub fn ffmpeg() -> OsString {
    tool("ffmpeg", "SQUISH_FFMPEG")
}

/// Resolve `ffprobe`: `SQUISH_FFPROBE` override, then beside squish.exe, then PATH.
pub fn ffprobe() -> OsString {
    tool("ffprobe", "SQUISH_FFPROBE")
}

fn tool(name: &str, env_var: &str) -> OsString {
    if let Some(value) = std::env::var_os(env_var).filter(|value| !value.is_empty()) {
        return value;
    }

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    resolve_tool(name, exe_dir.as_deref())
}

fn resolve_tool(name: &str, exe_dir: Option<&Path>) -> OsString {
    if let Some(dir) = exe_dir {
        let candidate = dir.join(tool_file_name(name));
        if candidate.is_file() {
            return candidate.into_os_string();
        }
    }
    OsString::from(name)
}

fn tool_file_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_a_tool_beside_the_executable() {
        let dir = std::env::temp_dir().join(format!("squish-tools-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let sibling = dir.join(tool_file_name("ffmpeg"));
        fs::write(&sibling, b"").unwrap();

        assert_eq!(resolve_tool("ffmpeg", Some(&dir)), sibling.into_os_string());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn falls_back_to_path_lookup_when_no_sibling_exists() {
        assert_eq!(resolve_tool("ffmpeg", None), OsString::from("ffmpeg"));
        assert_eq!(
            resolve_tool("ffprobe", Some(Path::new("Z:\\squish-missing-dir"))),
            OsString::from("ffprobe")
        );
    }
}
