//! Everything RomM Floppy Sync does apart from its window.

pub mod backup;
pub mod drive;
pub mod files;
pub mod log;
pub mod mode;
pub mod names;
pub mod picks;
pub mod plan;
pub mod romm;
pub mod saves;
pub mod swaplist;
pub mod sync;
pub mod testkit;
pub mod update;

/// What a long job reports while it runs.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Event {
    /// A new phase, such as the backup.
    Phase { text: String },
    Progress { done: usize, total: usize, text: String },
    Log { text: String },
    Warning { text: String },
}

/// Lets a long job report progress and notice that the user cancelled.
pub struct Job<'a> {
    pub report: &'a (dyn Fn(Event) + Sync),
    pub cancel: &'a std::sync::atomic::AtomicBool,
}

impl Job<'_> {
    pub fn phase(&self, text: impl Into<String>) {
        (self.report)(Event::Phase { text: text.into() });
    }
    pub fn log(&self, text: impl Into<String>) {
        (self.report)(Event::Log { text: text.into() });
    }
    pub fn warn(&self, text: impl Into<String>) {
        (self.report)(Event::Warning { text: text.into() });
    }
    pub fn progress(&self, done: usize, total: usize, text: impl Into<String>) {
        (self.report)(Event::Progress { done, total, text: text.into() });
    }
    pub fn check(&self) -> anyhow::Result<()> {
        if self.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            anyhow::bail!("Cancelled. Start it again to continue where it stopped.");
        }
        Ok(())
    }
}
