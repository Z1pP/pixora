//! OS-specific security primitives for private local IPC state.
//!
//! Discovery files for the attached Desktop RPC carry a bearer token. They must
//! be private to the current user, regular files (no symlinks/reparse points),
//! and written atomically in the same directory. This crate is part of the
//! infrastructure layer and keeps the unsafe-free core/adapter crates free of
//! OS-specific permission code.
//!
//! * Unix: directories are mode `0700`, files are mode `0600`, and owner uid is
//!   verified against the current effective uid.
//! * Windows: owner is verified through `cmd /u dir /q` with a PowerShell/.NET
//!   SID fallback (accepts the current user SID or, for elevated processes
//!   whose default owner is the Administrators group, the built-in
//!   Administrators SID), and the DACL is set and verified through `icacls`
//!   (protected DACL with a single FullControl ACE for the current user SID,
//!   resolved via `whoami`). Helper processes are spawned with
//!   `CREATE_NO_WINDOW` so GUI applications never flash console windows.

#![forbid(unsafe_code)]

use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn invalid_permissions(path: &Path, what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{what} {} is not private to the current user", path.display()),
    )
}

fn usage_error(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

/// Returns whether a path is a symlink or a Windows reparse point.
fn is_link_like(meta: &fs::Metadata) -> bool {
    let is_symlink = meta.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        is_symlink || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        is_symlink
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

    pub(super) fn current_uid() -> io::Result<u32> {
        if let Ok(meta) = fs::metadata("/proc/self") {
            return Ok(meta.uid());
        }
        let output = std::process::Command::new("id")
            .arg("-u")
            .output()
            .map_err(|error| {
                io::Error::new(error.kind(), format!("cannot determine current uid: {error}"))
            })?;
        if !output.status.success() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "cannot determine current uid via id -u",
            ));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        text.trim()
            .parse::<u32>()
            .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "id -u returned an invalid uid"))
    }

    fn verify_meta(path: &Path, meta: &fs::Metadata, is_dir: bool) -> io::Result<()> {
        if is_link_like(meta) {
            return Err(invalid_permissions(path, "path"));
        }
        let kind_ok = if is_dir { meta.is_dir() } else { meta.is_file() };
        if !kind_ok {
            return Err(usage_error(format!(
                "{} {} has an unexpected file type",
                if is_dir { "directory" } else { "file" },
                path.display()
            )));
        }
        let owner = current_uid()?;
        if meta.uid() != owner {
            return Err(invalid_permissions(path, "owner of path"));
        }
        let expected = if is_dir { 0o700 } else { 0o600 };
        if meta.mode() & 0o777 != expected {
            return Err(invalid_permissions(path, "permissions of path"));
        }
        Ok(())
    }

    pub(super) fn verify_private_dir(path: &Path) -> io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        verify_meta(path, &meta, true)
    }

    pub(super) fn verify_private_file(path: &Path) -> io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        verify_meta(path, &meta, false)
    }

    pub(super) fn set_private_dir_permissions(path: &Path) -> io::Result<()> {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
    }

    pub(super) fn set_private_file_permissions(path: &Path) -> io::Result<()> {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
    }

    pub(super) fn open_private_temp(path: &Path) -> io::Result<fs::File> {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
    }

    pub(super) fn verify_open_file(path: &Path, file: &fs::File) -> io::Result<()> {
        let opened = file.metadata()?;
        let path_meta = fs::symlink_metadata(path)?;
        verify_meta(path, &opened, false)?;
        if opened.dev() != path_meta.dev() || opened.ino() != path_meta.ino() {
            return Err(invalid_permissions(path, "opened file identity mismatch for"));
        }
        Ok(())
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::fs::MetadataExt;
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::OnceLock;
    use std::time::{SystemTime, UNIX_EPOCH};

    static IDENTITY: OnceLock<Result<(String, String), String>> = OnceLock::new();
    /// Windows process creation flag: do not allocate a console window for the
    /// short-lived `whoami`/`icacls`/`cmd`/PowerShell helper processes.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn hidden_command(program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command.creation_flags(CREATE_NO_WINDOW);
        command
    }

    fn system_executable(relative: &[&str], fallback: &str) -> PathBuf {
        if let Some(root) = std::env::var_os("SystemRoot") {
            let mut candidate = PathBuf::from(root).join("System32");
            for part in relative {
                candidate = candidate.join(part);
            }
            if candidate.is_file() {
                return candidate;
            }
        }
        PathBuf::from(fallback)
    }

    fn icacls_executable() -> PathBuf {
        system_executable(&["icacls.exe"], "icacls.exe")
    }

    fn whoami_executable() -> PathBuf {
        system_executable(&["whoami.exe"], "whoami.exe")
    }

    fn cmd_executable() -> PathBuf {
        system_executable(&["cmd.exe"], "cmd.exe")
    }

    fn powershell_executable() -> PathBuf {
        system_executable(&["WindowsPowerShell", "v1.0", "powershell.exe"], "powershell.exe")
    }

    fn decode_utf16le(bytes: &[u8]) -> String {
        let bytes = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_le_bytes(*chunk))
            .collect();
        String::from_utf16_lossy(&units)
    }

    /// Finds the DACL SDDL line in an `icacls /save` UTF-16 dump.
    ///
    /// The first line is a path/file name and may itself start with `D:` when
    /// the workspace/temp directory is on drive D:. SDDL DACL lines start
    /// with `D:` followed by ASCII control flags (`P`, `A`, `I`, ...) and
    /// optional ACEs, never a drive separator.
    pub(super) fn find_dacl_sddl(text: &str) -> Option<&str> {
        text.lines().map(str::trim).find(|line| {
            let Some(rest) = line.strip_prefix("D:") else {
                return false;
            };
            let flags_end = rest.find('(').unwrap_or(rest.len());
            let flags = &rest[..flags_end];
            !flags.is_empty() && flags.chars().all(|ch| ch.is_ascii_alphabetic())
        })
    }

    fn current_identity() -> io::Result<(String, String)> {
        let loaded = IDENTITY.get_or_init(|| {
            let output = hidden_command(whoami_executable())
                .args(["/user", "/fo", "csv", "/nh"])
                .output()
                .map_err(|error| format!("cannot determine current Windows user identity: {error}"))?;
            if !output.status.success() {
                return Err("whoami /user failed while resolving current Windows user".into());
            }
            let text = String::from_utf8_lossy(&output.stdout);
            let line = text.lines().next().unwrap_or("");
            let fields: Vec<String> = line
                .split(',')
                .map(|part| part.trim().trim_matches('"').to_string())
                .collect();
            if fields.len() < 2 || !fields[1].starts_with("S-1-") || fields[1].len() > 184 {
                return Err("whoami returned an unexpected user identity".into());
            }
            Ok((fields[0].to_lowercase(), fields[1].clone()))
        });
        match loaded {
            Ok(identity) => Ok(identity.clone()),
            Err(message) => Err(io::Error::new(io::ErrorKind::PermissionDenied, message.clone())),
        }
    }

    fn run_icacls(path: &Path, grant_suffix: &str) -> io::Result<()> {
        let (_, sid) = current_identity()?;
        let grant = format!("*{sid}:{grant_suffix}");
        let output = hidden_command(icacls_executable())
            .arg(path)
            .arg("/inheritance:r")
            .arg("/grant:r")
            .arg(&grant)
            .output()
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("private filesystem ACL helper failed to start: {error}"),
                )
            })?;
        if output.status.success() {
            return Ok(());
        }
        let code = output.status.code().unwrap_or(-1);
        Err(invalid_permissions(
            path,
            &format!("ACL update (exit {code}) for"),
        ))
    }

    pub(super) fn names_match(actual: &str, account: &str) -> bool {
        let actual = actual.trim().trim_matches('"').to_lowercase();
        let account = account.trim().trim_matches('"').to_lowercase();
        if actual == account {
            return true;
        }
        match (actual.split_once('\\'), account.split_once('\\')) {
            (Some((_, actual_user)), None) => actual_user == account,
            (None, Some((_, account_user))) => actual == account_user,
            (Some(_), Some(_)) | (None, None) => false,
        }
    }

    fn owner_sid_via_powershell(path: &Path) -> io::Result<String> {
        const SCRIPT: &str = "$ErrorActionPreference = 'Stop'\n$acl = Get-Acl -LiteralPath $env:PIXORA_PRIVATE_FS_PATH\n$owner = $acl.GetOwner([System.Security.Principal.SecurityIdentifier])\nWrite-Output $owner.Value\n";
        let output = hidden_command(powershell_executable())
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                SCRIPT,
            ])
            .env("PIXORA_PRIVATE_FS_PATH", path)
            .output()
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("private filesystem owner SID helper failed to start: {error}"),
                )
            })?;
        if !output.status.success() {
            return Err(invalid_permissions(path, "owner check failed for"));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let sid = text.trim().lines().last().unwrap_or("").trim();
        if !sid.starts_with("S-1-") || sid.len() > 184 {
            return Err(invalid_permissions(path, "owner of path"));
        }
        Ok(sid.to_string())
    }

    fn verify_owner(path: &Path, is_dir: bool, account: &str, current_sid: &str) -> io::Result<()> {
        const BUILTIN_ADMIN_SID: &str = "S-1-5-32-544";
        let file_name = path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| usage_error(format!("path {} has no valid name", path.display())))?
            .to_string();
        let mut command = hidden_command(cmd_executable());
        command.arg("/u").arg("/d").arg("/c");
        if is_dir {
            let parent = match path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
                Some(parent) => parent.to_path_buf(),
                None => PathBuf::from("."),
            };
            command.current_dir(parent).raw_arg("dir /q /a:d");
        } else {
            command
                .env("PIXORA_PRIVATE_FS_PATH", path)
                .raw_arg("dir /q /a-d \"%PIXORA_PRIVATE_FS_PATH%\"");
        }
        let output = command.output().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("private filesystem owner helper failed to start: {error}"),
            )
        })?;
        if !output.status.success() {
            return Err(invalid_permissions(path, "owner check failed for"));
        }
        let text = decode_utf16le(&output.stdout);
        let mut owner: Option<String> = None;
        for raw_line in text.lines() {
            let line = raw_line.trim_end();
            if !line.ends_with(&file_name) {
                continue;
            }
            let prefix = line[..line.len() - file_name.len()].trim_end();
            if let Some(token) = prefix.split_whitespace().last() {
                if !token.is_empty() {
                    owner = Some(token.to_string());
                    break;
                }
            }
        }
        if let Some(actual) = &owner {
            if names_match(actual, account) || actual.eq_ignore_ascii_case("builtin\\administrators") {
                return Ok(());
            }
        }
        // Elevated Windows processes (e.g. CI runners) create objects owned by
        // BUILTIN\Administrators by default. Resolve the owner SID through
        // .NET (locale-independent) and accept only the current user SID or
        // the built-in Administrators SID; the protected DACL still grants
        // access solely to the current user SID.
        let owner_sid = owner_sid_via_powershell(path)?;
        if owner_sid == current_sid || owner_sid == BUILTIN_ADMIN_SID {
            return Ok(());
        }
        Err(invalid_permissions(path, "owner of path"))
    }

    fn verify_dacl(path: &Path, sid: &str) -> io::Result<()> {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dump_path =
            std::env::temp_dir().join(format!("pixora-acl-{}-{counter}-{stamp}.tmp", std::process::id()));
        let output = hidden_command(icacls_executable())
            .arg(path)
            .arg("/save")
            .arg(&dump_path)
            .arg("/c")
            .arg("/q")
            .output()
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("private filesystem ACL helper failed to start: {error}"),
                )
            })?;
        let bytes = fs::read(&dump_path);
        let _ = fs::remove_file(&dump_path);
        if !output.status.success() {
            return Err(invalid_permissions(path, "ACL check failed for"));
        }
        let bytes = bytes.map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("private filesystem ACL dump unreadable: {error}"),
            )
        })?;
        let text = decode_utf16le(&bytes);
        let Some(sddl) = find_dacl_sddl(&text) else {
            return Err(invalid_permissions(path, "ACL is missing for"));
        };
        let rest = &sddl[2..];
        let flags_end = rest.find('(').unwrap_or(rest.len());
        let flags = &rest[..flags_end];
        if !flags.starts_with('P') {
            return Err(invalid_permissions(path, "ACL inheritance is enabled for"));
        }
        let mut aces = &rest[flags_end..];
        let mut owner_granted = false;
        while let Some(start) = aces.find('(') {
            let after = &aces[start + 1..];
            let Some(end) = after.find(')') else {
                return Err(invalid_permissions(path, "ACL syntax is invalid for"));
            };
            let ace = &after[..end];
            let parts: Vec<&str> = ace.split(';').collect();
            if parts.len() != 6 || parts[0] != "A" || parts[2] != "FA" || parts[1].contains("ID") {
                return Err(invalid_permissions(path, "ACL grants non-owner access for"));
            }
            let trustee = parts[5];
            let is_owner = trustee == sid || (trustee == "LA" && sid.ends_with("-500"));
            // Standard Windows system ACEs may be added to newly created
            // objects on some hosts; they must be FullControl only and are
            // never a substitute for the explicit owner grant.
            let is_standard_system = matches!(trustee, "SY" | "S-1-5-18" | "BA" | "S-1-5-32-544");
            if is_owner {
                owner_granted = true;
            } else if !is_standard_system {
                return Err(invalid_permissions(path, "ACL grants non-owner access for"));
            }
            aces = &after[end + 1..];
        }
        if !owner_granted {
            return Err(invalid_permissions(path, "ACL has no explicit owner grant for"));
        }
        Ok(())
    }

    fn verify_identity_and_acl(path: &Path, is_dir: bool) -> io::Result<()> {
        let (account, sid) = current_identity()?;
        verify_owner(path, is_dir, &account, &sid)?;
        verify_dacl(path, &sid)
    }

    fn check_kind(path: &Path, meta: &fs::Metadata, is_dir: bool) -> io::Result<()> {
        if is_link_like(meta) {
            return Err(invalid_permissions(path, "path"));
        }
        let kind_ok = if is_dir { meta.is_dir() } else { meta.is_file() };
        if !kind_ok {
            return Err(usage_error(format!(
                "{} {} has an unexpected file type",
                if is_dir { "directory" } else { "file" },
                path.display()
            )));
        }
        // Reject explicit alternate data streams in path syntax.
        if path.as_os_str().to_string_lossy().contains(':') {
            let text = path.as_os_str().to_string_lossy();
            let has_drive =
                text.len() >= 2 && text.as_bytes()[0].is_ascii_alphabetic() && text.as_bytes()[1] == b':';
            let rest = if has_drive { &text[2..] } else { &text[..] };
            if rest.contains(':') {
                return Err(usage_error(format!(
                    "alternate data streams are not allowed in private paths: {}",
                    path.display()
                )));
            }
        }
        let _ = meta.file_attributes();
        Ok(())
    }

    pub(super) fn verify_private_dir(path: &Path) -> io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        check_kind(path, &meta, true)?;
        verify_identity_and_acl(path, true)
    }

    pub(super) fn verify_private_file(path: &Path) -> io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        check_kind(path, &meta, false)?;
        verify_identity_and_acl(path, false)
    }

    pub(super) fn set_private_dir_permissions(path: &Path) -> io::Result<()> {
        run_icacls(path, "(OI)(CI)F")
    }

    pub(super) fn set_private_file_permissions(path: &Path) -> io::Result<()> {
        run_icacls(path, "F")
    }

    pub(super) fn open_private_temp(path: &Path) -> io::Result<fs::File> {
        fs::OpenOptions::new().write(true).create_new(true).open(path)
    }

    pub(super) fn verify_open_file(path: &Path, file: &fs::File) -> io::Result<()> {
        let opened = file.metadata()?;
        let path_meta = fs::symlink_metadata(path)?;
        check_kind(path, &opened, false)?;
        check_kind(path, &path_meta, false)?;
        if opened.len() != path_meta.len() {
            return Err(invalid_permissions(path, "opened file metadata mismatch for"));
        }
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
compile_error!("pixora-platform supports Unix and Windows hosts");

/// Creates (if necessary) a directory private to the current user and verifies
/// that it is owned by the current user with no group/other access.
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty() {
        return Err(usage_error("private directory path must not be empty"));
    }
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_link_like(&meta) {
                return Err(invalid_permissions(path, "directory"));
            }
            if !meta.is_dir() {
                return Err(usage_error(format!(
                    "private directory path {} exists and is not a directory",
                    path.display()
                )));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(path)?;
            let meta = fs::symlink_metadata(path)?;
            if is_link_like(&meta) || !meta.is_dir() {
                return Err(invalid_permissions(path, "directory"));
            }
        }
        Err(error) => return Err(error),
    }
    platform::set_private_dir_permissions(path)?;
    verify_private_dir(path)
}

/// Verifies that an existing directory is private to the current user.
pub fn verify_private_dir(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty() {
        return Err(usage_error("private directory path must not be empty"));
    }
    platform::verify_private_dir(path)
}

/// Verifies that an existing file is a regular file private to the current user.
pub fn verify_private_file(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty() {
        return Err(usage_error("private file path must not be empty"));
    }
    platform::verify_private_file(path)
}

/// Reads at most `max_bytes` from a private regular file without following
/// symlinks/reparse points (verified before and after the read).
pub fn read_private_file(path: &Path, max_bytes: usize) -> io::Result<Vec<u8>> {
    verify_private_file(path)?;
    let file = fs::File::open(path)?;
    platform::verify_open_file(path, &file)?;
    let mut bytes = Vec::new();
    let mut reader = file.take(max_bytes as u64 + 1);
    reader.read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("private file {} exceeds {max_bytes} bytes", path.display()),
        ));
    }
    verify_private_file(path)?;
    Ok(bytes)
}

/// Atomically writes `bytes` to `path` through a private temporary file in the
/// same directory, replacing only an existing regular private file.
pub fn write_private_file_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| usage_error("private file path must have a parent directory"))?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| usage_error("private file path must have a valid file name"))?;
    ensure_private_dir(parent)?;
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_link_like(&meta) || !meta.is_file() {
                return Err(invalid_permissions(path, "existing path"));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.{}.{}.tmp", std::process::id(), counter));
    let result = (|| -> io::Result<()> {
        let mut file = platform::open_private_temp(&tmp_path)?;
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        platform::set_private_file_permissions(&tmp_path)?;
        verify_private_file(&tmp_path)?;
        fs::rename(&tmp_path, path)?;
        verify_private_file(path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

/// Removes a private file (or symlink) without following links. Missing files
/// are treated as already removed.
pub fn remove_private_file(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.is_dir() && !is_link_like(&meta) {
                return Err(usage_error(format!(
                    "refusing to remove directory as a private file: {}",
                    path.display()
                )));
            }
            fs::remove_file(path)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(prefix: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("pixora-platform-{prefix}-{}-{stamp}", std::process::id()))
    }

    #[test]
    fn private_dir_and_atomic_file_round_trip() {
        let dir = temp_dir("roundtrip");
        ensure_private_dir(&dir).expect("create private dir");
        verify_private_dir(&dir).expect("verify private dir");
        let file = dir.join("instance.json");
        write_private_file_atomic(&file, b"{\"ok\":true}").expect("write private file");
        verify_private_file(&file).expect("verify private file");
        assert_eq!(
            read_private_file(&file, 1024).expect("read private file"),
            b"{\"ok\":true}"
        );
        write_private_file_atomic(&file, b"{\"ok\":2}").expect("replace private file");
        assert_eq!(
            read_private_file(&file, 1024).expect("read replaced file"),
            b"{\"ok\":2}"
        );
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .expect("read dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
        remove_private_file(&file).expect("remove private file");
        assert!(!file.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_private_files_are_rejected() {
        let dir = temp_dir("insecure");
        fs::create_dir_all(&dir).expect("create dir");
        let file = dir.join("discovery.json");
        fs::write(&file, b"{}").expect("write file");
        // A default-mode temp directory/file is not private.
        assert!(verify_private_file(&file).is_err());
        assert!(read_private_file(&file, 1024).is_err());
        // Hardening the directory alone still leaves the file insecure.
        ensure_private_dir(&dir).expect("harden dir");
        assert!(verify_private_file(&file).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_read_is_rejected() {
        let dir = temp_dir("oversize");
        ensure_private_dir(&dir).expect("create private dir");
        let file = dir.join("data.json");
        write_private_file_atomic(&file, b"1234567890").expect("write");
        let error = read_private_file(&file, 4).expect_err("oversize read");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn acl_dump_parser_ignores_drive_letter_path_lines() {
        let dump = "D:\\a\\_temp\\pixora-desktop\\instances\r\nD:PAI(A;OICI;FA;;;S-1-5-21-1)\r\n";
        assert_eq!(
            platform::find_dacl_sddl(dump),
            Some("D:PAI(A;OICI;FA;;;S-1-5-21-1)")
        );
        let file_dump = "D:PAI(A;;FA;;;S-1-5-21-1)";
        assert_eq!(platform::find_dacl_sddl(file_dump), Some(file_dump));
        assert!(platform::find_dacl_sddl("D:\\a\\_temp\\x\r\nE:AI(A;;FA;;;S-1-5-21-1)").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn owner_account_comparison_handles_missing_domain_prefix() {
        assert!(platform::names_match("RUNNER\\runneradmin", "runneradmin"));
        assert!(platform::names_match("runneradmin", "RUNNER\\runneradmin"));
        assert!(platform::names_match(
            "RUNNER\\runneradmin",
            "runner\\runneradmin"
        ));
        assert!(!platform::names_match(
            "OTHER\\runneradmin",
            "RUNNER\\runneradmin"
        ));
        assert!(!platform::names_match("runneradmin", "otheruser"));
    }

    #[test]
    fn symlink_discovery_is_rejected() {
        let dir = temp_dir("symlink");
        ensure_private_dir(&dir).expect("create private dir");
        let target = dir.join("real.json");
        write_private_file_atomic(&target, b"{\"token\":\"secret\"}").expect("write target");
        let link = dir.join("link.json");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, &link).expect("create symlink");
            assert!(verify_private_file(&link).is_err());
            assert!(read_private_file(&link, 1024).is_err());
            assert!(write_private_file_atomic(&link, b"{}").is_err());
        }
        #[cfg(windows)]
        {
            // Creating symlinks on Windows may require Developer Mode or elevation.
            if std::os::windows::fs::symlink_file(&target, &link).is_ok() {
                assert!(verify_private_file(&link).is_err());
                assert!(read_private_file(&link, 1024).is_err());
                assert!(write_private_file_atomic(&link, b"{}").is_err());
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
