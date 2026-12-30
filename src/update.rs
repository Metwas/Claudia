//! Finds newer releases on GitHub and installs them over the running copy.

use gtk::glib;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

pub const RELEASES_PAGE: &str = "https://github.com/Metwas/Claudia/releases/latest";
/// Written by the release workflow, in the format of GitHub's API. The API itself
/// allows only 60 requests an hour per internet connection, shared by everyone on it.
const LATEST: &str = "https://github.com/Metwas/Claudia/releases/latest/download/latest.json";
const MAX_SIZE: u64 = 200 * 1024 * 1024;

/// Set by our AppRun to the AppImage's own path.
const APPIMAGE_VAR: &str = "CLAUDIA_APPIMAGE";
static APPIMAGE: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Call first thing in `main`: removes the variable so terminals don't inherit it.
pub fn init() {
    let _ = APPIMAGE.set(std::env::var_os(APPIMAGE_VAR).filter(|p| !p.is_empty()).map(PathBuf::from));
    std::env::remove_var(APPIMAGE_VAR);
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    url: String,
    sha256: String,
}

/// The file an update replaces and the release asset that replaces it.
/// `None` for development builds and copies we didn't install.
fn target() -> Option<(PathBuf, String)> {
    let arch = std::env::consts::ARCH;
    if let Some(path) = APPIMAGE.get().cloned().flatten() {
        return Some((path, format!("Claudia-{arch}.AppImage")));
    }
    let installed = dirs::home_dir()?.join(".local/bin/claudia");
    // After an update, Linux reports the replaced program as "claudia (deleted)".
    let exe = std::env::current_exe().ok()?;
    let ours = exe == installed || exe.to_str()?.strip_suffix(" (deleted)").map(Path::new) == Some(&installed);
    ours.then(|| (installed, format!("claudia-{arch}")))
}

pub fn can_install() -> bool {
    target().is_some()
}

fn latest_url() -> String {
    #[cfg(debug_assertions)]
    if let Ok(url) = std::env::var("CLAUDIA_UPDATE_URL") {
        return url; // for trying updates out against a local server
    }
    LATEST.into()
}

fn get(url: &str, timeout: Duration, limit: u64) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(timeout)).build().into();
    let mut res = agent
        .get(url)
        .header("User-Agent", "claudia-updater")
        .call()
        .map_err(|e| match e {
            ureq::Error::StatusCode(404) => "no published release found".to_string(),
            ureq::Error::StatusCode(403 | 429) => "GitHub is limiting requests, try again later".to_string(),
            e => e.to_string(),
        })?;
    res.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| e.to_string())
}

/// The latest release if it is newer than this build. Blocks.
pub fn check() -> Result<Option<Update>, String> {
    let body = get(&latest_url(), Duration::from_secs(20), 4 * 1024 * 1024)?;
    let v: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    let asset = target().map(|(_, asset)| asset);
    parse_release(&v, env!("CARGO_PKG_VERSION"), asset.as_deref())
}

/// `asset` is `None` when this copy can't update itself; the version is still reported.
fn parse_release(v: &Value, current: &str, asset: Option<&str>) -> Result<Option<Update>, String> {
    let tag = v.get("tag_name").and_then(Value::as_str).ok_or("unexpected reply from GitHub")?;
    let version = tag.trim_start_matches('v').to_owned();
    if parse_version(&version).ok_or("unrecognised release version")? <= parse_version(current).unwrap_or_default() {
        return Ok(None);
    }
    let Some(asset) = asset else {
        return Ok(Some(Update { version, url: String::new(), sha256: String::new() }));
    };
    let found = v
        .get("assets")
        .and_then(Value::as_array)
        .and_then(|a| a.iter().find(|a| a.get("name").and_then(Value::as_str) == Some(asset)))
        .ok_or_else(|| format!("release {version} has no {asset}"))?;
    let field = |k: &str| found.get(k).and_then(Value::as_str);
    let url = field("browser_download_url").ok_or("release has no download link")?.to_owned();
    let sha256 = field("digest").and_then(|d| d.strip_prefix("sha256:")).ok_or("release has no checksum")?.to_owned();
    Ok(Some(Update { version, url, sha256 }))
}

fn parse_version(v: &str) -> Option<(u32, u32, u32)> {
    let mut parts = v.split('.').map(|p| p.parse().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

/// Downloads, verifies and installs `update`. Returns the program to restart. Blocks.
pub fn install(update: &Update) -> Result<PathBuf, String> {
    let (path, _) = target().ok_or("this copy can't update itself")?;
    let data = get(&update.url, Duration::from_secs(600), MAX_SIZE)?;
    replace_file(&path, &data, &update.sha256)?;
    Ok(path)
}

fn replace_file(path: &Path, data: &[u8], sha256: &str) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let sum = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, data);
    if sum.as_deref() != Some(sha256) {
        return Err("the download is damaged (checksum mismatch)".into());
    }
    // Written alongside, then renamed: a failure never leaves a broken install.
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".update");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, data)
        .and_then(|_| std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)))
        .and_then(|_| std::fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("couldn't write {}: {e}", path.display())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3-beta"), None);
        assert!(parse_version(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn releases() {
        let v = serde_json::json!({"tag_name": "v1.1.0", "assets": [
            {"name": "app", "browser_download_url": "https://x/app", "digest": "sha256:ab"}]});
        let update = parse_release(&v, "1.0.0", Some("app")).unwrap().unwrap();
        assert_eq!((update.version.as_str(), update.sha256.as_str()), ("1.1.0", "ab"));
        assert_eq!(parse_release(&v, "1.1.0", Some("app")), Ok(None));
        assert!(parse_release(&v, "1.0.0", Some("other")).is_err());
        assert!(parse_release(&v, "1.0.0", None).unwrap().is_some());
    }

    #[test]
    fn damaged_download_changes_nothing() {
        let path = std::env::temp_dir().join(format!("claudia-update-test-{}", std::process::id()));
        std::fs::write(&path, "old").unwrap();
        assert!(replace_file(&path, b"new", "00").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        let sum = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, b"new").unwrap();
        replace_file(&path, b"new", &sum).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        std::fs::remove_file(&path).unwrap();
    }
}
