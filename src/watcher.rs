//! Watching folders and the open file for changes made by other apps.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;
use notify_debouncer_mini::notify::{RecommendedWatcher, RecursiveMode};
use notify_debouncer_mini::{DebouncedEventBatch, Debouncer, new_debouncer};

/// What changed.
#[derive(Debug)]
pub enum Change {
    /// These paths (files or folders) changed.
    Paths(Vec<PathBuf>),
    /// Events were lost; anything may have changed.
    Everything,
}

/// How long to wait for a burst of events (an editor's save often makes
/// several) to settle before reporting it.
const SETTLE: Duration = Duration::from_millis(400);

pub struct Watcher {
    debouncer: Debouncer<RecommendedWatcher>,
    /// Watched paths, and whether each is watched recursively.
    watched: HashMap<PathBuf, bool>,
}

impl Watcher {
    /// Start a watcher that reports changes on `tx`.
    pub fn new(tx: UnboundedSender<Change>) -> notify_debouncer_mini::notify::Result<Self> {
        let debouncer = new_debouncer(SETTLE, move |result: notify_debouncer_mini::DebounceEventResult| {
            let change = match result {
                Ok(DebouncedEventBatch::Events(events)) => Change::Paths(events.into_iter().map(|e| e.path).collect()),
                // Rescan, errors, and any future kind of batch: check everything.
                _ => Change::Everything,
            };
            let _ = tx.unbounded_send(change);
        })?;
        Ok(Self { debouncer, watched: HashMap::new() })
    }

    /// Watch exactly these paths (`true` = including everything inside),
    /// adding and removing watches as needed.
    pub fn set(&mut self, wanted: HashMap<PathBuf, bool>) {
        let stale: Vec<PathBuf> = self
            .watched
            .iter()
            .filter(|(path, recursive)| wanted.get(*path) != Some(recursive))
            .map(|(path, _)| path.clone())
            .collect();
        for path in stale {
            let _ = self.debouncer.watcher().unwatch(&path);
            self.watched.remove(&path);
        }
        for (path, recursive) in wanted {
            if self.watched.contains_key(&path) {
                continue;
            }
            let mode = if recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
            match self.debouncer.watcher().watch(&path, mode) {
                Ok(()) => {
                    self.watched.insert(path, recursive);
                }
                Err(err) => eprintln!("mscribe: can't watch {}: {err}", path.display()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt as _;

    /// A real file change in a watched folder is reported.
    #[test]
    fn reports_changes() {
        let dir = std::env::temp_dir().join(format!("mscribe-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let mut watcher = Watcher::new(tx).unwrap();
        watcher.set(HashMap::from([(dir.clone(), true)]));
        // FSEvents needs a moment before it reports.
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(dir.join("note.md"), "hello").unwrap();

        let got = futures::executor::block_on(async {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                let next = futures::future::select(rx.next(), futures_timer(Duration::from_millis(200))).await;
                if let futures::future::Either::Left((Some(change), _)) = next {
                    match change {
                        Change::Paths(paths) if paths.iter().any(|p| p.ends_with("note.md")) => return true,
                        Change::Everything => return true,
                        _ => {}
                    }
                }
            }
            false
        });
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(got, "no change reported for note.md");
    }

    /// A tiny timer future for the test, without an async runtime.
    fn futures_timer(d: Duration) -> futures::future::BoxFuture<'static, ()> {
        let (tx, rx) = futures::channel::oneshot::channel::<()>();
        std::thread::spawn(move || {
            std::thread::sleep(d);
            let _ = tx.send(());
        });
        Box::pin(async move {
            let _ = rx.await;
        })
    }
}
