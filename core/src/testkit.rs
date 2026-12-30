//! Amiga Test Kit, a free boot disk by the author of FlashFloppy that tests the hardware.

use crate::files::{exists, write_new};
use crate::romm::web_agent;
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read};
use std::path::Path;

pub const TOOLS_DIR: &str = "_Tools";
// For a newer release, change all three values.
const URL: &str = "https://github.com/keirf/amiga-stuff/releases/download/testkit-v1.21/AmigaTestKit-1.21.zip";
const ADF: &str = "AmigaTestKit-1.21.adf";
const SHA256: &str = "abe7426c93619a7bb61ce10e3e66a4747fcaf22acd1d1876310033faa700ad28"; // the .adf

/// Returns true if it was added, and false if it was there already.
pub fn add(root: &Path) -> Result<bool> {
    let target = root.join(TOOLS_DIR).join(ADF);
    if exists(&target) {
        return Ok(false);
    }
    let mut r = web_agent().get(URL).call()?;
    if !r.status().is_success() {
        bail!("GitHub answered with error {}", r.status().as_u16());
    }
    let data = r.body_mut().with_config().limit(50 << 20).read_to_vec()?;
    let mut zip = zip::ZipArchive::new(Cursor::new(data))?;
    let name = zip.file_names().find(|n| n.ends_with(".adf")).context("no disk in the zip")?.to_string();
    let mut adf = vec![];
    zip.by_name(&name)?.take(10 << 20).read_to_end(&mut adf)?;
    let hash: String = Sha256::digest(&adf).iter().map(|b| format!("{b:02x}")).collect();
    if hash != SHA256 {
        bail!("checksum mismatch");
    }
    write_new(&target, &adf)?;
    Ok(true)
}
