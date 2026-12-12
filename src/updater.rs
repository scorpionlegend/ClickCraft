#[cfg(any(target_os = "linux", target_os = "windows"))]
use std::env;
#[cfg(target_os = "linux")]
use std::process::Stdio;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use crate::hotkey::Hotkeys;
use directories::ProjectDirs;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const API_URL: &str = "https://api.github.com/repos/scorpionlegend/ClickCraft/releases/latest";
#[cfg(target_os = "linux")]
const APP_ID: &str = "io.github.scorpionlegend.clickcraft";
const MAX_UPDATE_SIZE: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct AvailableUpdate {
    pub version: String,
    asset: ReleaseAsset,
    checksum: ReleaseAsset,
}

#[derive(Clone, Debug, Default, Deserialize, serde::Serialize)]
#[serde(default)]
pub struct Settings {
    pub auto_updates: bool,
    pub hotkeys: Hotkeys,
    pub builder_mode: bool,
}

#[derive(Clone, Debug, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<ReleaseAsset>,
}

#[derive(Clone, Debug, Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
enum PackageKind {
    WindowsExe,
    WindowsMsi,
    MacPackage,
    Flatpak,
    AppImage,
    Debian,
    Rpm,
    LinuxArchive,
}

impl PackageKind {
    fn suffix(self) -> &'static str {
        match self {
            Self::WindowsExe => "-windows-x86_64.exe",
            Self::WindowsMsi => "-windows-x86_64.msi",
            Self::MacPackage if cfg!(target_arch = "aarch64") => "-macos-apple-silicon.pkg",
            Self::MacPackage => "-macos-intel.pkg",
            Self::Flatpak => "-linux-x86_64.flatpak",
            Self::AppImage => "-linux-x86_64.AppImage",
            Self::Debian => "-linux-x86_64.deb",
            Self::Rpm => "-linux-x86_64.rpm",
            Self::LinuxArchive => "-linux-x86_64.tar.gz",
        }
    }

    fn from_environment() -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        {
            let executable = env::current_exe().map_err(|error| error.to_string())?;
            let path = executable.to_string_lossy().to_ascii_lowercase();
            return if path.contains("\\program files\\") {
                Ok(Self::WindowsMsi)
            } else {
                Ok(Self::WindowsExe)
            };
        }
        #[cfg(target_os = "macos")]
        {
            return Ok(Self::MacPackage);
        }
        #[cfg(target_os = "linux")]
        {
            if env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists() {
                return Ok(Self::Flatpak);
            }
            if env::var_os("APPIMAGE").is_some() {
                return Ok(Self::AppImage);
            }
            let executable = env::current_exe().map_err(|error| error.to_string())?;
            if package_owns_file("dpkg-query", &["-S"], &executable) {
                return Ok(Self::Debian);
            }
            if package_owns_file("rpm", &["-qf"], &executable) {
                return Ok(Self::Rpm);
            }
            return Ok(Self::LinuxArchive);
        }
        #[allow(unreachable_code)]
        Err("Automatic updates are not supported on this platform.".into())
    }
}

#[cfg(target_os = "linux")]
fn package_owns_file(program: &str, args: &[&str], path: &Path) -> bool {
    Command::new(program)
        .args(args)
        .arg(path)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

pub fn load_settings() -> Result<Settings, String> {
    let path = settings_path()?;
    match fs::read(&path) {
        Ok(bytes) => {
            let settings: Settings = serde_json::from_slice(&bytes)
                .map_err(|error| format!("Could not read settings: {error}"))?;
            if let Err(error) = settings.hotkeys.validate() {
                return Err(error);
            }
            Ok(settings)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(error) => Err(format!("Could not read settings: {error}")),
    }
}

pub fn save_settings(settings: &Settings) -> Result<(), String> {
    if let Err(error) = settings.hotkeys.validate() {
        return Err(error);
    }
    let path = settings_path()?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create settings directory: {error}"))?;
    }
    let bytes = serde_json::to_vec_pretty(settings)
        .map_err(|error| format!("Could not encode settings: {error}"))?;
    fs::write(path, bytes).map_err(|error| format!("Could not save settings: {error}"))
}

fn settings_path() -> Result<PathBuf, String> {
    ProjectDirs::from("io.github", "scorpionlegend", "ClickCraft")
        .map(|dirs| dirs.config_dir().join("settings.json"))
        .ok_or_else(|| "Could not determine the user configuration directory.".into())
}

pub fn check_for_update() -> Result<Option<AvailableUpdate>, String> {
    let response = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(30))
        .build()
        .get(API_URL)
        .set("User-Agent", "ClickCraft-updater")
        .call()
        .map_err(|error| format!("Could not check for updates: {error}"))?;
    let release: Release = response
        .into_json()
        .map_err(|error| format!("Could not parse GitHub release information: {error}"))?;
    let latest = parse_release_version(&release.tag_name)?;
    let current = Version::parse(env!("CARGO_PKG_VERSION"))
        .map_err(|error| format!("Invalid current application version: {error}"))?;
    if latest <= current {
        return Ok(None);
    }

    let kind = PackageKind::from_environment()?;
    let suffix = kind.suffix();
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name.ends_with(suffix))
        .cloned()
        .ok_or_else(|| format!("Release {} does not include {suffix}.", release.tag_name))?;
    let checksum = release
        .assets
        .iter()
        .find(|asset| asset.name == "SHA256SUMS.txt")
        .cloned()
        .ok_or_else(|| "The release is missing its SHA256SUMS.txt file.".to_owned())?;
    validate_release_asset(&asset)?;
    validate_release_asset(&checksum)?;
    Ok(Some(AvailableUpdate {
        version: latest.to_string(),
        asset,
        checksum,
    }))
}

fn parse_release_version(tag: &str) -> Result<Version, String> {
    Version::parse(tag.strip_prefix('v').unwrap_or(tag))
        .map_err(|error| format!("Invalid release version {tag:?}: {error}"))
}

fn validate_release_asset(asset: &ReleaseAsset) -> Result<(), String> {
    let prefix = "https://github.com/scorpionlegend/ClickCraft/releases/download/";
    if !asset.browser_download_url.starts_with(prefix)
        || asset.name.contains('/')
        || asset.name.contains('\\')
        || asset.name.contains("..")
        || asset.size > MAX_UPDATE_SIZE
    {
        return Err(format!("Release asset {} is not valid.", asset.name));
    }
    Ok(())
}

pub fn download_and_install(update: &AvailableUpdate) -> Result<(), String> {
    let cache_dir = ProjectDirs::from("io.github", "scorpionlegend", "ClickCraft")
        .ok_or_else(|| "Could not determine the update cache directory.".to_owned())?
        .cache_dir()
        .to_path_buf();
    fs::create_dir_all(&cache_dir)
        .map_err(|error| format!("Could not create update cache directory: {error}"))?;

    let checksum_bytes = download_asset(&update.checksum)?;
    let expected_hash = checksum_for_asset(&checksum_bytes, &update.asset.name)?;
    let downloaded = download_asset(&update.asset)?;
    let actual_hash = format!("{:x}", Sha256::digest(&downloaded));
    if actual_hash != expected_hash {
        return Err(format!(
            "Checksum verification failed for {}.",
            update.asset.name
        ));
    }

    let package_path = cache_dir.join(&update.asset.name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&package_path)
        .or_else(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                fs::remove_file(&package_path)?;
                File::create(&package_path)
            } else {
                Err(error)
            }
        })
        .map_err(|error| format!("Could not create downloaded update: {error}"))?;
    file.write_all(&downloaded)
        .map_err(|error| format!("Could not save downloaded update: {error}"))?;
    file.sync_all()
        .map_err(|error| format!("Could not flush downloaded update: {error}"))?;

    install_package(&package_path)
}

fn download_asset(asset: &ReleaseAsset) -> Result<Vec<u8>, String> {
    let response = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(60))
        .build()
        .get(&asset.browser_download_url)
        .set("User-Agent", "ClickCraft-updater")
        .call()
        .map_err(|error| format!("Could not download {}: {error}", asset.name))?;
    let mut bytes = Vec::with_capacity(asset.size.min(MAX_UPDATE_SIZE) as usize);
    response
        .into_reader()
        .take(MAX_UPDATE_SIZE + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Could not read {}: {error}", asset.name))?;
    if bytes.len() as u64 != asset.size {
        return Err(format!("Downloaded {} has an unexpected size.", asset.name));
    }
    Ok(bytes)
}

fn checksum_for_asset(checksums: &[u8], asset_name: &str) -> Result<String, String> {
    let checksums = std::str::from_utf8(checksums)
        .map_err(|error| format!("The release checksum file is not UTF-8: {error}"))?;
    checksums
        .lines()
        .find_map(|line| {
            let mut fields = line.split_whitespace();
            let checksum = fields.next()?;
            let file = fields.next()?.trim_start_matches('*');
            (file == asset_name).then(|| checksum.to_ascii_lowercase())
        })
        .filter(|checksum| {
            checksum.len() == 64 && checksum.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .ok_or_else(|| format!("No valid checksum was found for {asset_name}."))
}

fn install_package(package: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if package
            .extension()
            .is_some_and(|extension| extension == "msi")
        {
            Command::new("msiexec.exe")
                .args(["/i"])
                .arg(package)
                .args(["/passive", "/norestart"])
                .spawn()
                .map_err(|error| format!("Could not start the Windows installer: {error}"))?;
        } else {
            replace_and_restart(package)?;
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        install_macos_package(package)?;
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    {
        install_linux_package(package)?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    Err("Automatic updates are not supported on this platform.".into())
}

#[cfg(target_os = "macos")]
fn install_macos_package(package: &Path) -> Result<(), String> {
    let command = format!(
        "sleep 2; /usr/sbin/installer -pkg {} -target /",
        shell_quote(package)
    );
    let script = format!(
        "do shell script {} with administrator privileges",
        applescript_quote(&command)
    );
    Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .spawn()
        .map_err(|error| format!("Could not start the macOS installer: {error}"))?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}

#[cfg(target_os = "macos")]
fn applescript_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(target_os = "linux")]
fn install_linux_package(package: &Path) -> Result<(), String> {
    if env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").exists() {
        let user_install = Command::new("flatpak-spawn")
            .args(["--host", "flatpak", "info", "--user", APP_ID])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        let mut command = Command::new("flatpak-spawn");
        command.args(["--host"]);
        if user_install {
            command.args([
                "flatpak",
                "install",
                "--user",
                "--bundle",
                "--noninteractive",
                "--assumeyes",
                "--reinstall",
            ]);
        } else {
            command.args([
                "pkexec",
                "flatpak",
                "install",
                "--system",
                "--bundle",
                "--noninteractive",
                "--assumeyes",
                "--reinstall",
            ]);
        }
        command
            .arg(package)
            .spawn()
            .map_err(|error| format!("Could not start the Flatpak updater: {error}"))?;
        return Ok(());
    }
    if env::var_os("APPIMAGE").is_some() {
        let current = env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .ok_or_else(|| "The current AppImage path is unavailable.".to_owned())?;
        return launch_replace_helper(package, &current);
    }
    let executable = env::current_exe().map_err(|error| error.to_string())?;
    if package_owns_file("dpkg-query", &["-S"], &executable) {
        return Command::new("pkexec")
            .args(["apt-get", "install", "-y"])
            .arg(package)
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("Could not start the Debian package installer: {error}"));
    }
    if package_owns_file("rpm", &["-qf"], &executable) {
        return Command::new("pkexec")
            .args(["rpm", "-Uvh", "--replacepkgs"])
            .arg(package)
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("Could not start the RPM package installer: {error}"));
    }
    let cache_dir = package
        .parent()
        .ok_or_else(|| "The update cache directory is unavailable.".to_owned())?;
    let status = Command::new("tar")
        .args(["-xzf"])
        .arg(package)
        .args(["-C", cache_dir.to_string_lossy().as_ref(), "clickcraft"])
        .status()
        .map_err(|error| format!("Could not unpack the Linux update: {error}"))?;
    if !status.success() {
        return Err("Could not unpack the Linux update.".into());
    }
    replace_and_restart(&cache_dir.join("clickcraft"))
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn replace_and_restart(new_executable: &Path) -> Result<(), String> {
    let executable = env::current_exe().map_err(|error| error.to_string())?;
    self_replace::self_replace(new_executable)
        .map_err(|error| format!("Could not replace the ClickCraft executable: {error}"))?;
    Command::new(executable).spawn().map_err(|error| {
        format!("The update was installed but could not restart ClickCraft: {error}")
    })?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn launch_replace_helper(source: &Path, destination: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;

    let dirs = ProjectDirs::from("io.github", "scorpionlegend", "ClickCraft")
        .ok_or_else(|| "Could not determine the update cache directory.".to_owned())?;
    fs::create_dir_all(dirs.cache_dir())
        .map_err(|error| format!("Could not create update cache directory: {error}"))?;
    let helper = dirs.cache_dir().join("clickcraft-update.sh");
    let log = dirs.cache_dir().join("update.log");
    fs::write(
        &helper,
        "#!/bin/sh\nset -eu\npid=\"$1\"\nsrc=\"$2\"\ndest=\"$3\"\nlog=\"$4\"\nexec >>\"$log\" 2>&1\nwhile kill -0 \"$pid\" 2>/dev/null; do sleep 1; done\ntmp=\"$dest.update\"\nold=\"$dest.old\"\ninstall -m 755 \"$src\" \"$tmp\"\nmv -f \"$dest\" \"$old\"\nmv -f \"$tmp\" \"$dest\"\nrm -f \"$old\"\n\"$dest\" >/dev/null 2>&1 &\n",
    )
    .map_err(|error| format!("Could not write update helper: {error}"))?;
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700))
        .map_err(|error| format!("Could not secure update helper: {error}"))?;
    Command::new(&helper)
        .arg(std::process::id().to_string())
        .arg(source)
        .arg(destination)
        .arg(log)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("Could not start update helper: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::{Hotkey, Hotkeys, Modifiers};
    use rdev::Key;

    #[test]
    fn parses_release_versions_with_or_without_prefix() {
        assert_eq!(
            parse_release_version("v0.1.1").unwrap(),
            Version::new(0, 1, 1)
        );
        assert_eq!(
            parse_release_version("0.1.1").unwrap(),
            Version::new(0, 1, 1)
        );
        assert!(parse_release_version("vnot-a-version").is_err());
    }

    #[test]
    fn update_settings_default_to_disabled_when_unset() {
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert!(!settings.auto_updates);
    }

    #[test]
    fn settings_keep_hotkeys_and_default_them_for_older_files() {
        let older: Settings = serde_json::from_str(r#"{"auto_updates":true}"#).unwrap();
        assert!(older.auto_updates);
        assert_eq!(older.hotkeys, Hotkeys::default());
        assert!(!older.builder_mode);

        let settings = Settings {
            auto_updates: false,
            builder_mode: true,
            hotkeys: Hotkeys {
                record: Hotkey::new(Key::F6, Modifiers::default()),
                playback: Hotkey::new(Key::F7, Modifiers::default()),
            },
        };
        let restored: Settings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(restored.hotkeys, settings.hotkeys);
        assert!(restored.builder_mode);
    }

    #[test]
    fn checksums_match_only_named_assets_and_sha256_values() {
        let checksum = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  ClickCraft-v0.1.1-linux-x86_64.deb\n";
        assert_eq!(
            checksum_for_asset(checksum.as_bytes(), "ClickCraft-v0.1.1-linux-x86_64.deb").unwrap(),
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        );
        assert!(checksum_for_asset(checksum.as_bytes(), "other.deb").is_err());
        assert!(checksum_for_asset(b"bad  package.deb\n", "package.deb").is_err());
    }

    #[test]
    fn release_assets_must_be_https_assets_from_the_project_release() {
        let valid = ReleaseAsset {
            name: "ClickCraft-v0.1.1-linux-x86_64.deb".into(),
            browser_download_url:
                "https://github.com/scorpionlegend/ClickCraft/releases/download/v0.1.1/package.deb"
                    .into(),
            size: 128,
        };
        assert!(validate_release_asset(&valid).is_ok());
        assert!(validate_release_asset(&ReleaseAsset {
            browser_download_url: "http://example.com/package.deb".into(),
            ..valid.clone()
        })
        .is_err());
        assert!(validate_release_asset(&ReleaseAsset {
            name: "../package.deb".into(),
            ..valid.clone()
        })
        .is_err());
        assert!(validate_release_asset(&ReleaseAsset {
            size: MAX_UPDATE_SIZE + 1,
            ..valid
        })
        .is_err());
    }
}
