//! The parts of the RomM API that are needed.

use anyhow::{bail, Context, Result};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

pub const SCOPES: &str = "roms.read, collections.read and roms.user.write";
const MAX_DOWNLOAD: u64 = 2 << 30;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RomFile {
    pub id: i64,
    pub file_name: String,
    #[serde(default)]
    pub file_size_bytes: u64,
    #[serde(default)]
    pub sha1_hash: Option<String>,
    #[serde(default)]
    pub missing_from_fs: bool,
}

impl RomFile {
    pub fn sha1(&self) -> Option<&str> {
        self.sha1_hash.as_deref().filter(|h| !h.is_empty())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Rom {
    pub id: i64,
    #[serde(default)]
    pub name: Option<String>,
    pub fs_name: String,
    #[serde(default)]
    pub path_cover_small: Option<String>,
    #[serde(default)]
    pub files: Vec<RomFile>,
    /// The whole game is gone. RomM does not always say so for its files.
    #[serde(default)]
    pub missing_from_fs: bool,
    #[serde(default)]
    pub platform_slug: Option<String>,
    /// Not known on older servers.
    #[serde(default)]
    pub has_notes: Option<bool>,
}

impl Rom {
    pub fn title(&self) -> &str {
        self.name.as_deref().filter(|n| !n.is_empty()).unwrap_or(&self.fs_name)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Collection {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub rom_count: usize,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Note {
    pub id: i64,
    pub title: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub is_public: bool,
}

#[derive(Deserialize)]
struct Platform {
    id: i64,
    slug: String,
}

#[derive(Deserialize)]
struct Page {
    items: Vec<Rom>,
    total: usize,
}

pub struct Romm {
    url: String,
    token: String,
    agent: ureq::Agent,
}

/// Tidy an address typed by the user. Without a scheme it becomes https.
pub fn normalize_url(url: &str) -> String {
    let url = url.trim().trim_end_matches('/');
    if url.is_empty() || url.contains("://") {
        url.to_string()
    } else {
        format!("https://{url}")
    }
}

pub fn web_agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::PlatformVerifier) // so that private CAs work
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_recv_body(Some(Duration::from_secs(600)))
        .user_agent("romm-floppy-sync")
        .build()
        .into()
}

impl Romm {
    pub fn new(url: &str, token: &str) -> Romm {
        Romm { url: normalize_url(url), token: token.trim().to_string(), agent: web_agent() }
    }

    fn check(status: u16, writing: bool) -> Result<()> {
        match status {
            200..=299 => Ok(()),
            401 => bail!("RomM rejected the token. It may have expired: make a new one in Settings."),
            403 if writing => bail!(
                "The token may not save notes. Make one that also has the scope roms.user.write."
            ),
            403 => bail!("The token lacks a scope. It needs {SCOPES}."),
            404 => bail!("RomM could not find this (404). Check the server address."),
            _ => bail!("RomM answered with error {status}."),
        }
    }

    fn get(&self, path: &str) -> Result<Vec<u8>> {
        let mut r = self
            .agent
            .get(format!("{}{path}", self.url))
            .header("Authorization", format!("Bearer {}", self.token))
            .call()
            .context("Could not reach RomM")?;
        Self::check(r.status().as_u16(), false)?;
        r.body_mut().with_config().limit(MAX_DOWNLOAD).read_to_vec().context("Download broke off")
    }

    fn json<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        serde_json::from_slice(&self.get(path)?)
            .context("Unexpected answer. Is this the address of a RomM server?")
    }

    pub fn collections(&self) -> Result<Vec<Collection>> {
        let mut all: Vec<Collection> = self.json("/api/collections")?;
        all.sort_by_key(|c| c.name.to_lowercase());
        Ok(all)
    }

    /// The games of a collection.
    pub fn roms(&self, collection: i64) -> Result<Vec<Rom>> {
        self.pages(&format!("collection_id={collection}"))
    }

    /// All games of some platforms. Games that are gone from the server are left out.
    pub fn library(&self, slugs: &[&str]) -> Result<Vec<Rom>> {
        // The list of platforms needs a scope that tokens of earlier versions do not have.
        let all = self.json::<Vec<Platform>>("/api/platforms").or_else(|_| self.find_platforms())?;
        let ids: Vec<String> = all.iter().filter(|p| slugs.contains(&p.slug.as_str()))
            .map(|p| format!("platform_ids={}", p.id)).collect();
        if ids.is_empty() {
            return Ok(vec![]); // without a filter, RomM would answer with every game it has
        }
        let mut roms = self.pages(&ids.join("&"))?;
        // Older servers ignore the filter and answer with every platform.
        let wanted = |r: &Rom| r.platform_slug.as_deref().is_none_or(|s| slugs.contains(&s));
        roms.retain(|r| !r.missing_from_fs && wanted(r));
        Ok(roms)
    }

    /// Find the platforms that have games: ask for a game of a platform not seen yet, until
    /// there is none.
    fn find_platforms(&self) -> Result<Vec<Platform>> {
        #[derive(Deserialize)]
        struct Game {
            platform_id: i64,
            platform_slug: String,
        }
        #[derive(Deserialize)]
        struct Found {
            items: Vec<Game>,
        }
        let mut seen: Vec<Platform> = vec![];
        loop {
            let not: String = seen.iter().map(|p| format!("&platform_ids={}", p.id)).collect();
            let page: Found = self.json(&format!("/api/roms?limit=1&offset=0&platforms_logic=none{not}"))?;
            match page.items.into_iter().next() {
                Some(g) if seen.iter().any(|s| s.id == g.platform_id) => {
                    bail!("The token cannot list platforms. Make one that also has the scope platforms.read.")
                }
                Some(g) => seen.push(Platform { id: g.platform_id, slug: g.platform_slug }),
                None => return Ok(seen),
            }
        }
    }

    fn pages(&self, filter: &str) -> Result<Vec<Rom>> {
        let mut roms: Vec<Rom> = vec![];
        loop {
            let page: Page = self.json(&format!(
                "/api/roms?{filter}&with_files=true&group_by_meta_id=false\
                 &limit=100&offset={}",
                roms.len()
            ))?;
            let last = page.items.is_empty();
            roms.extend(page.items);
            if last || roms.len() >= page.total {
                roms.sort_by_key(|r| r.id);
                roms.dedup_by_key(|r| r.id);
                return Ok(roms);
            }
        }
    }

    pub fn notes(&self, rom: i64) -> Result<Vec<Note>> {
        self.json(&format!("/api/roms/{rom}/notes"))
    }

    /// The notes of many games, a few at a time.
    pub fn all_notes(&self, roms: &[Rom]) -> Result<Vec<Vec<Note>>> {
        let next = AtomicUsize::new(0);
        let out: Mutex<Vec<Option<Result<Vec<Note>>>>> =
            Mutex::new(roms.iter().map(|_| None).collect());
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(rom) = roms.get(i) else { break };
                    let notes = if rom.has_notes == Some(false) { Ok(vec![]) } else { self.notes(rom.id) };
                    if notes.is_err() {
                        next.store(roms.len(), Ordering::Relaxed); // no point in going on
                    }
                    out.lock().unwrap()[i] = Some(notes);
                });
            }
        });
        let out = out.into_inner().unwrap();
        let mut notes = Vec::with_capacity(out.len());
        let mut incomplete = false;
        for n in out {
            match n {
                Some(n) => notes.push(n?),
                None => incomplete = true,
            }
        }
        if incomplete {
            bail!("Could not read all notes from RomM");
        }
        Ok(notes)
    }

    /// Create the note, or replace its content if there is one.
    pub fn save_note(&self, rom: i64, title: &str, content: Option<&str>) -> Result<()> {
        let mine: Vec<Note> = self
            .notes(rom)?
            .into_iter()
            .filter(|n| !n.is_public && n.title.trim().eq_ignore_ascii_case(title))
            .collect();
        let base = format!("{}/api/roms/{rom}/notes", self.url);
        let auth = format!("Bearer {}", self.token);
        let body = |content: &str| serde_json::json!({"title": title, "content": content, "is_public": false});
        let send = |r: Result<ureq::http::Response<ureq::Body>, ureq::Error>| -> Result<()> {
            Self::check(r.context("Could not reach RomM")?.status().as_u16(), true)
        };
        let mut rest = mine.iter();
        if let Some(content) = content {
            match rest.next() {
                Some(n) => send(
                    self.agent
                        .put(format!("{base}/{}", n.id))
                        .header("Authorization", &auth)
                        .send_json(body(content)),
                )?,
                None => send(
                    self.agent.post(&base).header("Authorization", &auth).send_json(body(content)),
                )?,
            }
        }
        for n in rest {
            send(self.agent.delete(format!("{base}/{}", n.id)).header("Authorization", &auth).call())?;
        }
        Ok(())
    }

    /// Download a file. `plain` files are checked against RomM's checksum; for archives RomM
    /// hashes the contents instead of the file.
    pub fn download(&self, rom: i64, f: &RomFile, plain: bool) -> Result<Vec<u8>> {
        let name = utf8_percent_encode(&f.file_name, NON_ALPHANUMERIC);
        let data = self.get(&format!("/api/roms/{rom}/content/{name}?file_ids={}", f.id))?;
        if data.len() as u64 != f.file_size_bytes {
            bail!("got {} bytes, expected {}", data.len(), f.file_size_bytes);
        }
        if let (true, Some(expected)) = (plain, f.sha1()) {
            if !sha1_hex(&data).eq_ignore_ascii_case(expected) {
                bail!("checksum mismatch");
            }
        }
        Ok(data)
    }

    pub fn cover(&self, path: &str) -> Result<Vec<u8>> {
        // Only from this server, and the query holds a date with a space in it.
        let path = path.split('?').next().unwrap_or("");
        if !path.starts_with("/assets/") {
            bail!("no cover");
        }
        self.get(&path.replace(' ', "%20"))
    }
}

pub fn sha1_hex(data: &[u8]) -> String {
    Sha1::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert_eq!(normalize_url(" romm.example.org/ "), "https://romm.example.org");
        assert_eq!(normalize_url("http://nas:8080"), "http://nas:8080");
    }
}
