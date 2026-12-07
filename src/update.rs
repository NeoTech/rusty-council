//! `council update`: replace this program with the latest GitHub release.
//!
//! Nothing is fetched unless you ask. The download is checked against the
//! release's `SHA256SUMS`, which catches damage, not a hijacked account.

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/NeoTech/rusty-council/releases/latest";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const LIMIT: u64 = 200 * 1024 * 1024;

pub struct Release {
    pub version: String,
    /// File name and download address.
    assets: Vec<(String, String)>,
}

/// The release file built for this system.
fn asset_name() -> Result<String> {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "macos",
        "windows" => "windows",
        other => bail!("no releases are built for {other}; build from source"),
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => bail!("no releases are built for {other}; build from source"),
    };
    let ending = if os == "windows" { ".exe" } else { "" };
    Ok(format!("council-{os}-{arch}{ending}"))
}

fn get(url: &str) -> Result<Vec<u8>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .https_only(true)
        .build()
        .into();
    let response = agent.get(url).header("user-agent", "rusty-council").call();
    let mut response = match response {
        Err(ureq::Error::StatusCode(404)) => bail!("no release has been published yet"),
        other => other.with_context(|| format!("could not fetch {url}"))?,
    };
    Ok(response.body_mut().with_config().limit(LIMIT).read_to_vec()?)
}

fn numbers(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.trim_start_matches('v').split('.').map(str::parse);
    let found = [parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?];
    parts.next().is_none().then_some(found)
}

fn newer(candidate: &str, current: &str) -> bool {
    matches!((numbers(candidate), numbers(current)), (Some(a), Some(b)) if a > b)
}

fn parse(json: &[u8]) -> Result<Release> {
    let v: serde_json::Value = serde_json::from_slice(json)?;
    let version = v["tag_name"].as_str().context("the release has no tag")?.trim_start_matches('v').to_string();
    let assets = v["assets"].as_array().into_iter().flatten().filter_map(|a| {
        Some((a["name"].as_str()?.to_string(), a["browser_download_url"].as_str()?.to_string()))
    });
    Ok(Release { version, assets: assets.collect() })
}

/// The latest release, if it is newer than this program.
pub fn check() -> Result<Option<Release>> {
    let release = parse(&get(LATEST)?)?;
    Ok(newer(&release.version, CURRENT).then_some(release))
}

/// What to tell someone who asked from inside the chat.
pub fn notice() -> String {
    match check() {
        Ok(Some(r)) => format!("council {} is out (you have {CURRENT}). Quit and run: council update", r.version),
        Ok(None) => format!("council {CURRENT} is up to date"),
        Err(e) => format!("could not check for updates: {e:#}"),
    }
}

/// The hash listed for `name` in a `sha256sum` style file.
fn expected(sums: &str, name: &str) -> Option<String> {
    let line = sums.lines().find(|l| l.split_whitespace().nth(1).is_some_and(|f| f.trim_start_matches('*') == name))?;
    line.split_whitespace().next().map(str::to_lowercase)
}

fn install(release: &Release) -> Result<()> {
    let name = asset_name()?;
    let url = |wanted: &str| {
        let found = release.assets.iter().find(|(n, _)| n == wanted);
        found.map(|(_, u)| u.as_str()).with_context(|| format!("release {} has no {wanted}", release.version))
    };
    let sums = String::from_utf8(get(url("SHA256SUMS")?)?)?;
    let want = expected(&sums, &name).with_context(|| format!("SHA256SUMS does not list {name}"))?;
    let program = get(url(&name)?)?;
    let got: String = Sha256::digest(&program).iter().map(|b| format!("{b:02x}")).collect();
    if got != want {
        bail!("the download does not match its checksum; nothing was changed");
    }
    let this = std::env::current_exe()?;
    let folder = this.parent().context("cannot tell where council is installed")?;
    let temporary = folder.join(format!(".council-update-{}", std::process::id()));
    std::fs::write(&temporary, program).with_context(|| format!("cannot write in {}", folder.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o755))?;
    }
    // Handles replacing a program that is running, which Windows makes awkward.
    let replaced = self_replace::self_replace(&temporary);
    let _ = std::fs::remove_file(&temporary);
    replaced.context("could not replace the program")
}

/// The `update` command. With `only_check`, change nothing.
pub fn run(only_check: bool) -> Result<()> {
    let Some(release) = check()? else {
        println!("council {CURRENT} is up to date");
        return Ok(());
    };
    if only_check {
        println!("council {} is available (you have {CURRENT}). Run: council update", release.version);
        return Ok(());
    }
    println!("updating {CURRENT} -> {} ...", release.version);
    install(&release)?;
    println!("done. council {} starts next time.", release.version);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_and_reads_releases() {
        assert!(newer("v0.2.0", "0.1.9"));
        assert!(newer("0.10.0", "0.9.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("nightly", "0.1.0"));
        let json = br#"{"tag_name":"v1.2.3","assets":[{"name":"a","browser_download_url":"https://x/a"}]}"#;
        let release = parse(json).unwrap();
        assert_eq!((release.version.as_str(), release.assets.len()), ("1.2.3", 1));
        assert_eq!(expected("AB12  council-linux-x64\ncd34 *other\n", "council-linux-x64").as_deref(), Some("ab12"));
        assert_eq!(expected("cd34 *other\n", "other").as_deref(), Some("cd34"));
        assert_eq!(expected("cd34  other\n", "oth"), None);
    }
}
