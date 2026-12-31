//! A file that tells what the last job did, for when something went wrong.

use crate::Event;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

pub struct Log(Mutex<Option<File>>);

impl Log {
    /// Starts a new log. Without one, everything still works.
    pub fn start(path: &Path, title: &str) -> Log {
        let log = Log(Mutex::new(File::create(path).ok()));
        log.line(&format!("{title}, version {}", env!("CARGO_PKG_VERSION")));
        log
    }

    pub fn line(&self, text: &str) {
        if let Some(f) = self.0.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = writeln!(f, "{} {text}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
        }
    }

    pub fn event(&self, e: &Event) {
        match e {
            Event::Phase { text } => self.line(&format!("== {text}")),
            Event::Log { text } => self.line(text),
            Event::Warning { text } => self.line(&format!("WARNING: {text}")),
            Event::Progress { .. } => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_events() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("last.log");
        for _ in 0..2 {
            let log = Log::start(&path, "Sync");
            log.event(&Event::Phase { text: "Copying".into() });
            log.event(&Event::Progress { done: 1, total: 2, text: "x".into() });
            log.event(&Event::Warning { text: "oh no".into() });
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 3, "only the last job: {text}");
        assert!(text.contains("== Copying") && text.contains("WARNING: oh no"));
        Log::start(&dir.path().join("no/such/folder"), "x").line("fine");
    }
}
