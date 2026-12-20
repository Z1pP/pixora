//! App-mode desktop window launcher (P10).
//!
//! Zero-dependency, safe-Rust implementation of a standalone desktop window:
//! detects an installed Chromium browser (Microsoft Edge, Google Chrome or
//! Chromium) and launches it in `--app=<loopback-url>` mode with a dedicated
//! profile directory, so the embedded UI renders in its own window without
//! tabs or address bar. When no Chromium browser is available, the caller
//! falls back to printing the URL.
//!
//! This is the only `pixora-desktop` module allowed to spawn an external
//! process (`std::process::Command`), and it only launches the local browser
//! executable with the loopback UI URL built by `WebServer::url()`.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// Environment override for an explicit Chromium browser executable
/// (tests / isolated setups).
pub const BROWSER_ENV: &str = "PIXORA_DESKTOP_BROWSER";
/// Environment override for the dedicated app-window browser profile directory.
pub const PROFILE_DIR_ENV: &str = "PIXORA_DESKTOP_APP_PROFILE_DIR";
/// Initial app window size (`--window-size=<w>,<h>`).
pub const APP_WINDOW_SIZE: &str = "1440,900";

/// Result of attempting to launch the app-mode window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchOutcome {
    /// A Chromium browser was spawned in `--app` mode.
    Launched {
        /// Browser executable that was launched.
        browser: PathBuf,
        /// Dedicated profile directory passed via `--user-data-dir`.
        profile_dir: PathBuf,
    },
    /// No usable browser was found or spawning failed; the caller should
    /// keep serving and print the URL for manual opening.
    Unavailable {
        /// Human-readable reason (never contains the UI token).
        reason: String,
    },
}

/// Dedicated app-window profile directory (`PIXORA_DESKTOP_APP_PROFILE_DIR`
/// or `<temp>/pixora-desktop/app-profile`).
pub fn default_profile_dir() -> PathBuf {
    env::var_os(PROFILE_DIR_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| env::temp_dir().join("pixora-desktop").join("app-profile"))
}

/// Builds the Chromium command-line arguments for an app-mode window.
pub fn launch_args(url: &str, profile_dir: &Path) -> Vec<String> {
    vec![
        format!("--app={url}"),
        format!("--user-data-dir={}", profile_dir.display()),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        format!("--window-size={APP_WINDOW_SIZE}"),
    ]
}

/// Returns candidate Chromium browser executables for the current platform,
/// in preference order.
pub fn browser_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(target_os = "windows")]
    {
        let bases = ["ProgramFiles(x86)", "ProgramFiles", "LocalAppData"];
        let browsers = [
            "Microsoft\\Edge\\Application\\msedge.exe",
            "Google\\Chrome\\Application\\chrome.exe",
            "Chromium\\Application\\chrome.exe",
        ];
        for browser in browsers {
            for base in bases {
                if let Some(root) = env::var_os(base) {
                    out.push(PathBuf::from(root).join(browser));
                }
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let mut app_dirs = Vec::new();
        if let Some(home) = env::var_os("HOME") {
            app_dirs.push(PathBuf::from(home).join("Applications"));
        }
        app_dirs.push(PathBuf::from("/Applications"));
        let browsers = [
            "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "Google Chrome.app/Contents/MacOS/Google Chrome",
            "Chromium.app/Contents/MacOS/Chromium",
        ];
        for browser in browsers {
            for app_dir in &app_dirs {
                out.push(app_dir.join(browser));
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for name in [
            "microsoft-edge",
            "microsoft-edge-stable",
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
        ] {
            if let Some(found) = find_in_path(name) {
                out.push(found);
            }
        }
    }
    out
}

#[cfg(all(unix, not(target_os = "macos")))]
fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// Returns the first existing file among `candidates`.
pub fn detect_browser_in(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|candidate| candidate.is_file()).cloned()
}

/// Resolves the browser executable: an explicit override is authoritative
/// (an invalid override is not silently replaced by auto-detection).
pub fn resolve_browser_from(env_override: Option<&Path>, candidates: &[PathBuf]) -> Option<PathBuf> {
    match env_override {
        Some(path) if !path.as_os_str().is_empty() => path.is_file().then(|| path.to_path_buf()),
        _ => detect_browser_in(candidates),
    }
}

/// Resolves the browser executable from `PIXORA_DESKTOP_BROWSER` or platform
/// auto-detection.
pub fn resolve_browser() -> Option<PathBuf> {
    let override_path = env::var_os(BROWSER_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    resolve_browser_from(override_path.as_deref(), &browser_candidates())
}

/// Builds the detached browser `Command` (null stdio; no console window for
/// GUI browser processes spawned from a console on Windows).
pub fn command_for(browser: &Path, args: &[String]) -> Command {
    let mut command = Command::new(browser);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn spawn_browser(browser: &Path, args: &[String]) -> io::Result<()> {
    let mut child: Child = command_for(browser, args).spawn()?;
    // Reap the child when it exits without blocking the UI server.
    let _ = std::thread::Builder::new()
        .name("pixora-app-window".into())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

/// Launches `url` in a standalone Chromium app window.
///
/// Never blocks the caller; the browser child is reaped on a background
/// thread. The UI server keeps running until the user stops it.
pub fn launch(url: &str) -> LaunchOutcome {
    let Some(browser) = resolve_browser() else {
        let reason = match env::var_os(BROWSER_ENV).filter(|value| !value.is_empty()) {
            Some(raw) => format!(
                "{BROWSER_ENV} points to {}, which is not an executable file",
                PathBuf::from(raw).display()
            ),
            None => "no Chromium browser (Microsoft Edge, Google Chrome or Chromium) was found".to_string(),
        };
        return LaunchOutcome::Unavailable { reason };
    };
    let profile_dir = default_profile_dir();
    if let Err(error) = fs::create_dir_all(&profile_dir) {
        return LaunchOutcome::Unavailable {
            reason: format!(
                "cannot create app window profile directory {}: {error}",
                profile_dir.display()
            ),
        };
    }
    let args = launch_args(url, &profile_dir);
    match spawn_browser(&browser, &args) {
        Ok(()) => LaunchOutcome::Launched { browser, profile_dir },
        Err(error) => LaunchOutcome::Unavailable {
            reason: format!("cannot launch {}: {error}", browser.display()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn test_dir(tag: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = env::temp_dir().join(format!("pixora-app-window-{tag}-{}-{nonce}", std::process::id()));
        fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    #[test]
    fn launch_args_target_loopback_url_with_dedicated_profile() {
        let url = "http://127.0.0.1:4242/#token=abc";
        let profile = Path::new("C:/tmp/pixora-profile");
        let args = launch_args(url, profile);
        assert_eq!(args[0], format!("--app={url}"));
        assert_eq!(args[1], format!("--user-data-dir={}", profile.display()));
        assert!(args.iter().any(|arg| arg == "--no-first-run"));
        assert!(args.iter().any(|arg| arg == "--no-default-browser-check"));
        assert!(args.iter().any(|arg| arg == "--window-size=1440,900"));
        assert_eq!(args.len(), 5);

        let command = command_for(Path::new("msedge.exe"), &args);
        let passed: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(passed, args);
    }

    #[test]
    fn detection_prefers_first_existing_candidate_and_override_is_authoritative() {
        let dir = test_dir("detect");
        let missing = dir.join("missing-browser");
        let second = dir.join("second-browser");
        let third = dir.join("third-browser");
        fs::write(&second, b"").expect("write second");
        fs::write(&third, b"").expect("write third");
        let candidates = vec![missing.clone(), second.clone(), third.clone()];

        assert_eq!(detect_browser_in(&candidates), Some(second.clone()));
        assert_eq!(
            resolve_browser_from(Some(&third), &candidates),
            Some(third.clone())
        );
        // An invalid explicit override is authoritative and fails closed.
        assert_eq!(resolve_browser_from(Some(&missing), &candidates), None);
        assert_eq!(resolve_browser_from(None, &candidates), Some(second));
        assert_eq!(detect_browser_in(&[missing]), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn candidate_list_for_this_platform_is_well_formed() {
        let candidates = browser_candidates();
        // All candidates are absolute-ish paths with a browser file name and
        // the list may be empty on minimal systems without any browser.
        for candidate in &candidates {
            assert!(candidate.is_absolute(), "candidate {candidate:?}");
            assert!(candidate.file_name().is_some(), "candidate {candidate:?}");
        }
    }
}
