//! Looks for a newer version of this program on GitHub.

use crate::romm::web_agent;
use anyhow::{bail, Context, Result};

pub const RELEASES: &str = "https://api.github.com/repos/stanstrup/romm-floppy-sync/releases?per_page=20";

fn parse(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.strip_prefix('v').unwrap_or(version).split('.').map(|p| p.parse().ok());
    let out = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(out)
}

/// The newest version in GitHub's list, if it is newer than `current`.
fn newest(releases: &serde_json::Value, current: &str) -> Option<String> {
    let all = releases.as_array()?.iter().filter(|r| r["draft"] != true);
    let best = all.filter_map(|r| parse(r["tag_name"].as_str()?)).max()?;
    (best > parse(current)?).then(|| best.map(|n| n.to_string()).join("."))
}

pub fn check(url: &str, current: &str) -> Result<Option<String>> {
    let mut r = web_agent().get(url).header("Accept", "application/vnd.github+json").call()
        .context("Could not reach GitHub")?;
    if !r.status().is_success() {
        bail!("GitHub answered with error {}", r.status().as_u16());
    }
    Ok(newest(&r.body_mut().read_json()?, current))
}

#[cfg(test)]
mod tests {
    #[test]
    fn newest() {
        let list = serde_json::json!([
            {"tag_name": "v0.9.0"}, {"tag_name": "v0.10.1", "prerelease": true},
            {"tag_name": "v2.0.0", "draft": true}, {"tag_name": "nightly"}, {"tag_name": "v3.0.0-rc1"},
        ]);
        let newest = |current| super::newest(&list, current);
        assert_eq!(newest("0.9.0").as_deref(), Some("0.10.1"));
        assert_eq!(newest("0.10.1"), None);
        assert_eq!(newest("1.0.0"), None);
        assert_eq!(super::newest(&serde_json::json!({"message": "rate limit"}), "0.1.0"), None);
    }
}
