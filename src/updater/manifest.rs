use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::time::Duration;

pub const MANIFEST_SCHEMA: u32 = 1;
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
pub const MAX_UPDATE_BYTES: u64 = 200 * 1024 * 1024;
pub const RELEASES_FALLBACK_URL: &str = "https://github.com/H1gor1/Limi/releases";

pub const DEFAULT_MANIFEST_URL: &str = match option_env!("LIMI_UPDATE_URL") {
    Some(url) if !url.is_empty() => url,
    _ => "https://github.com/H1gor1/Limi/releases/latest/download/latest.json",
};

const ALLOWED_EXTRA_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub schema: u32,
    pub version: String,
    #[serde(default)]
    pub published_at: String,
    #[serde(default)]
    pub release_url: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub installers: HashMap<String, InstallerAsset>,
    #[serde(default)]
    pub updates: HashMap<String, UpdateAsset>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallerAsset {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateAsset {
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub format: UpdateFormat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateFormat {
    Exe,
    Appimage,
    AppTarGz,
}

pub fn current_platform_key() -> Option<&'static str> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        Some("windows-x86_64")
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Some("linux-x86_64")
    }
    #[cfg(target_os = "macos")]
    {
        Some("macos-universal")
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        target_os = "macos"
    )))]
    {
        None
    }
}

pub fn parse_semver(raw: &str) -> Result<semver::Version, String> {
    let trimmed = raw.trim();
    let normalized = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    semver::Version::parse(normalized).map_err(|e| format!("Invalid version string {raw:?}: {e}"))
}

pub fn is_newer_version(remote: &str, current: &str) -> Result<bool, String> {
    Ok(parse_semver(remote)? > parse_semver(current)?)
}

pub(crate) fn validate_sha256(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn extract_host(url: &str, allow_local_http: bool) -> Result<String, String> {
    if url
        .chars()
        .any(|c| c.is_ascii_control() || c.is_whitespace())
    {
        return Err("Update URL contains invalid whitespace or control characters.".into());
    }
    let (is_http, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (false, rest)
    } else if allow_local_http {
        if let Some(rest) = url.strip_prefix("http://") {
            (true, rest)
        } else {
            return Err("Update URL must use HTTPS.".into());
        }
    } else {
        return Err("Update URL must use HTTPS.".into());
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err("Update URL has an invalid host.".into());
    }

    let host = if let Some(bracketed) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = bracketed.split_once(']') else {
            return Err("Update URL has a malformed IPv6 host.".into());
        };
        if !tail.is_empty() && !tail.starts_with(':') {
            return Err("Update URL has a malformed port.".into());
        }
        ipv6
    } else if let Some((h, port)) = authority.split_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err("Update URL has a malformed port.".into());
        }
        h
    } else {
        authority
    };

    if host.is_empty() {
        return Err("Update URL has an empty host.".into());
    }
    let host_lower = host.to_ascii_lowercase();
    if is_http && host_lower != "127.0.0.1" && host_lower != "localhost" {
        return Err("Non-HTTPS URLs are only allowed for loopback tests.".into());
    }
    Ok(host_lower)
}

pub(crate) fn validate_allowed_url(
    url: &str,
    manifest_host: &str,
    allow_local_http: bool,
) -> Result<(), String> {
    let host = extract_host(url, allow_local_http)?;
    if host == manifest_host || ALLOWED_EXTRA_HOSTS.contains(&host.as_str()) {
        Ok(())
    } else {
        Err(format!(
            "Update download host {host:?} is not permitted by this release manifest."
        ))
    }
}

pub fn http_agent(timeout: Duration, allow_local_http: bool) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(!allow_local_http)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_global(Some(timeout))
        .user_agent(format!("limi/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

pub fn parse_and_validate(
    bytes: &[u8],
    manifest_url: &str,
    allow_local_http: bool,
) -> Result<ReleaseManifest, String> {
    let manifest_host = extract_host(manifest_url, allow_local_http)?;
    let manifest: ReleaseManifest = serde_json::from_slice(bytes)
        .map_err(|e| format!("Could not parse release manifest: {e}"))?;
    if manifest.schema != MANIFEST_SCHEMA {
        return Err(format!(
            "Unsupported release manifest schema version {}.",
            manifest.schema
        ));
    }
    parse_semver(&manifest.version)?;
    if !manifest.release_url.is_empty() {
        validate_allowed_url(&manifest.release_url, &manifest_host, allow_local_http)?;
    }
    for (platform, asset) in &manifest.installers {
        validate_allowed_url(&asset.url, &manifest_host, allow_local_http)?;
        if !validate_sha256(&asset.sha256) {
            return Err(format!(
                "Invalid SHA-256 checksum for installer {platform}."
            ));
        }
        if asset.size == 0 || asset.size > MAX_UPDATE_BYTES {
            return Err(format!("Invalid file size for installer {platform}."));
        }
    }
    for (platform, asset) in &manifest.updates {
        validate_allowed_url(&asset.url, &manifest_host, allow_local_http)?;
        if !validate_sha256(&asset.sha256) {
            return Err(format!("Invalid SHA-256 checksum for update {platform}."));
        }
        if asset.size == 0 || asset.size > MAX_UPDATE_BYTES {
            return Err(format!("Invalid file size for update {platform}."));
        }
    }
    Ok(manifest)
}

pub fn fetch_manifest(
    manifest_url: &str,
    allow_local_http: bool,
) -> Result<ReleaseManifest, String> {
    extract_host(manifest_url, allow_local_http)?;
    let agent = http_agent(Duration::from_secs(30), allow_local_http);
    let response = agent
        .get(manifest_url)
        .call()
        .map_err(|e| format!("Could not check for updates: {e}"))?;
    if let Some(len) = response.body().content_length() {
        if len > MAX_MANIFEST_BYTES {
            return Err("Release manifest exceeds maximum allowed size.".into());
        }
    }
    let mut reader = response
        .into_body()
        .into_reader()
        .take(MAX_MANIFEST_BYTES + 1);
    let mut buf = Vec::new();
    reader
        .read_to_end(&mut buf)
        .map_err(|e| format!("Could not read release manifest: {e}"))?;
    if buf.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("Release manifest exceeds maximum allowed size.".into());
    }
    parse_and_validate(&buf, manifest_url, allow_local_http)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest_json(schema: u32, host: &str, sha: &str) -> Vec<u8> {
        format!(
            r#"{{
                "schema": {schema},
                "version": "0.2.0",
                "published_at": "2026-11-28T18:00:00Z",
                "release_url": "https://github.com/H1gor1/Limi/releases/tag/v0.2.0",
                "notes": "Bug fixes and updater support.",
                "installers": {{
                    "linux-x86_64": {{
                        "url": "https://{host}/Limi-0.2.0-linux-x86_64.AppImage",
                        "sha256": "{sha}",
                        "size": 1024
                    }}
                }},
                "updates": {{
                    "linux-x86_64": {{
                        "url": "https://{host}/Limi-0.2.0-linux-x86_64.AppImage",
                        "sha256": "{sha}",
                        "size": 1024,
                        "format": "appimage"
                    }},
                    "macos-universal": {{
                        "url": "https://objects.githubusercontent.com/Limi-0.2.0-macos-universal.app.tar.gz",
                        "sha256": "{sha}",
                        "size": 2048,
                        "format": "app-tar-gz"
                    }}
                }}
            }}"#
        )
        .into_bytes()
    }

    #[test]
    fn parses_valid_manifest_and_compares_semver() {
        let sha = "a".repeat(64);
        let bytes = sample_manifest_json(1, "limi.example.com", &sha);
        let manifest = parse_and_validate(
            &bytes,
            "https://limi.example.com/updates/latest.json",
            false,
        )
        .expect("valid manifest");
        assert_eq!(manifest.version, "0.2.0");
        assert_eq!(
            manifest.updates["macos-universal"].format,
            UpdateFormat::AppTarGz
        );
        assert!(is_newer_version("0.2.0", "0.1.0").unwrap());
        assert!(is_newer_version("v0.2.0", "0.1.9").unwrap());
        assert!(!is_newer_version("0.2.0-rc.1", "0.2.0").unwrap());
        assert!(!is_newer_version("0.1.0", "0.1.0").unwrap());
    }

    #[test]
    fn rejects_unsupported_schema_disallowed_host_and_bad_sha() {
        let sha = "b".repeat(64);
        let manifest_url = "https://limi.example.com/updates/latest.json";

        let wrong_schema = sample_manifest_json(2, "limi.example.com", &sha);
        assert!(parse_and_validate(&wrong_schema, manifest_url, false).is_err());

        let evil_host = sample_manifest_json(1, "evil.example.net", &sha);
        assert!(parse_and_validate(&evil_host, manifest_url, false).is_err());

        let bad_sha = sample_manifest_json(1, "github.com", "not-hex");
        assert!(parse_and_validate(&bad_sha, manifest_url, false).is_err());
    }

    #[test]
    fn enforces_https_and_rejects_userinfo_urls() {
        assert!(extract_host("http://limi.example.com/latest.json", false).is_err());
        assert!(extract_host("https://user@github.com/file", false).is_err());
        assert_eq!(
            extract_host("https://GITHUB.COM/H1gor1/Limi", false).unwrap(),
            "github.com"
        );
    }
}
