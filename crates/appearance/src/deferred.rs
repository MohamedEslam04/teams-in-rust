//! Files written on a thread of their own, so the thread that saves never waits for the disk: a
//! save ends with an fsync, which a busy disk can hold for seconds, and the app saves its
//! preferences and its window state on the UI thread (issue #287).
//!
//! [`Writer`] keeps the newest value per file and writes one file at a time; what it has not
//! written yet is what a read of that file gets ([`Writer::waiting`]), so a read right after a
//! save sees the new value. [`Writer::flush`] waits until everything queued is on disk (the quit).
//!
//! The preferences files go through [`write_file`] and [`read_file`]: at once (tests, tools)
//! until the app calls [`write_in_background`], on the writer thread after that.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

/// Writes values to files on a thread of its own: the newest value per file, one file at a time,
/// in the order the files were first queued.
pub struct Writer<T> {
    save: Save<T>,
    queue: Mutex<Queue<T>>,
    /// Held while a value is written: writes never overlap, and [`Writer::flush`] waits for the
    /// one under way.
    disk: Mutex<()>,
    /// A writing thread runs (or is starting).
    running: AtomicBool,
}

/// Writes one value to its file.
type Save<T> = Box<dyn Fn(&Path, &T) + Send + Sync>;

struct Queue<T> {
    /// The newest value of each file not written yet.
    waiting: Vec<(PathBuf, T)>,
    /// The value being written now.
    writing: Option<(PathBuf, T)>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<T: Clone + Send + 'static> Writer<T> {
    /// `save` writes one value to its file (and logs a failure: nobody waits for it).
    pub fn new(save: impl Fn(&Path, &T) + Send + Sync + 'static) -> Arc<Writer<T>> {
        Arc::new(Writer {
            save: Box::new(save),
            queue: Mutex::new(Queue {
                waiting: Vec::new(),
                writing: None,
            }),
            disk: Mutex::new(()),
            running: AtomicBool::new(false),
        })
    }

    /// Writes `value` to `path` soon, on the writing thread; returns at once. A value of the same
    /// file still waiting is replaced.
    pub fn queue(self: &Arc<Self>, path: PathBuf, value: T) {
        {
            let mut q = lock(&self.queue);
            match q.waiting.iter_mut().find(|(p, _)| *p == path) {
                Some(slot) => slot.1 = value,
                None => q.waiting.push((path, value)),
            }
        }
        if self.running.swap(true, Ordering::AcqRel) {
            return;
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new()
            .name("ironteams-writer".into())
            .spawn(move || me.drain());
        if let Err(err) = spawned {
            tracing::warn!(%err, "no writing thread: the file is written here");
            self.running.store(false, Ordering::Release);
            self.flush();
        }
    }

    /// The newest value of `path` that is not on disk yet (waiting, or being written).
    pub fn waiting(&self, path: &Path) -> Option<T> {
        let q = lock(&self.queue);
        q.waiting
            .iter()
            .chain(q.writing.as_ref())
            .find(|(p, _)| p == path)
            .map(|(_, v)| v.clone())
    }

    /// Writes everything waiting here, after the write under way: once it returns, every value
    /// queued before is on disk (or failed).
    pub fn flush(&self) {
        let _disk = lock(&self.disk);
        while self.write_next() {}
    }

    /// Writes the oldest waiting file; false when none waits. Called with `disk` held.
    fn write_next(&self) -> bool {
        let next = {
            let mut q = lock(&self.queue);
            if q.waiting.is_empty() {
                return false;
            }
            let next = q.waiting.remove(0);
            q.writing = Some(next.clone());
            next
        };
        (self.save)(&next.0, &next.1);
        lock(&self.queue).writing = None;
        true
    }

    /// The writing thread: writes until nothing waits.
    fn drain(&self) {
        loop {
            self.flush();
            self.running.store(false, Ordering::Release);
            // A value queued after the flush, while `running` was still set, started no thread:
            // this one writes it, unless a new thread already took over.
            if lock(&self.queue).waiting.is_empty() || self.running.swap(true, Ordering::AcqRel) {
                return;
            }
        }
    }
}

/// The preferences files' writer.
static FILES: LazyLock<Arc<Writer<Vec<u8>>>> = LazyLock::new(|| {
    Writer::new(|path, body: &Vec<u8>| {
        let _ = write_now(path, body);
    })
});

/// Whether [`write_file`] queues (the app) or writes at once (tests, tools).
static BACKGROUND: AtomicBool = AtomicBool::new(false);

/// From now on [`write_file`] returns at once and the file is written on the writer thread. The
/// app calls it at start; call [`flush_files`] before the process ends.
pub fn write_in_background() {
    BACKGROUND.store(true, Ordering::Relaxed);
}

/// Writes `body` to `path` atomically (a temp file in the same folder, fsynced, renamed over
/// it): at once, or soon on the writer thread once [`write_in_background`] was called. There a
/// failure is only logged.
pub fn write_file(path: &Path, body: Vec<u8>) -> io::Result<()> {
    if BACKGROUND.load(Ordering::Relaxed) {
        FILES.queue(path.to_path_buf(), body);
        Ok(())
    } else {
        write_now(path, &body)
    }
}

/// The content of `path`: what [`write_file`] has not written yet, else the file.
pub fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    match FILES.waiting(path) {
        Some(body) => Ok(body),
        None => std::fs::read(path),
    }
}

/// Waits until every file [`write_file`] queued is on disk (the quit).
pub fn flush_files() {
    FILES.flush();
}

/// The atomic write itself: temp file `.<name>.<pid>.tmp`, fsync, rename; the temp is removed
/// on failure.
fn write_now(path: &Path, body: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("prefs");
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let write = (|| {
        std::fs::create_dir_all(dir)?;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(body)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    match &write {
        Ok(()) => tracing::debug!(file = name, "preferences saved"),
        Err(err) => {
            tracing::warn!(%err, file = name, "saving the preferences file failed");
            if let Err(err) = std::fs::remove_file(&tmp) {
                tracing::debug!(%err, "the temporary preferences file was not removed");
            }
        }
    }
    write
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Condvar;
    use std::time::{Duration, Instant};

    /// A disk that holds every write until the test lets it go, and what reached it.
    #[derive(Default)]
    struct SlowDisk {
        open: Mutex<bool>,
        opened: Condvar,
        written: Mutex<Vec<(String, u32)>>,
    }

    impl SlowDisk {
        fn save(&self, path: &Path, v: u32) {
            let open = self.open.lock().unwrap();
            let _open = self
                .opened
                .wait_timeout_while(open, Duration::from_secs(10), |o| !*o)
                .unwrap();
            let name = path.to_string_lossy().into_owned();
            self.written.lock().unwrap().push((name, v));
        }

        fn open(&self) {
            *self.open.lock().unwrap() = true;
            self.opened.notify_all();
        }
    }

    #[test]
    fn a_slow_disk_never_holds_the_saver_and_reads_see_the_newest_value() {
        let disk = Arc::new(SlowDisk::default());
        let d = disk.clone();
        let writer = Writer::new(move |p: &Path, v: &u32| d.save(p, *v));
        let (a, b) = (PathBuf::from("a.json"), PathBuf::from("b.json"));
        let started = Instant::now();
        writer.queue(a.clone(), 1);
        // The writing thread has taken it and waits on the disk.
        while !lock(&writer.queue).waiting.is_empty() {
            assert!(started.elapsed() < Duration::from_secs(5), "never taken");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(writer.waiting(&a), Some(1), "being written: still read");
        writer.queue(a.clone(), 2);
        writer.queue(b.clone(), 7);
        writer.queue(a.clone(), 3);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "queueing waited for the disk"
        );
        assert_eq!(writer.waiting(&a), Some(3), "a read sees the newest value");
        assert_eq!(writer.waiting(&b), Some(7));
        assert!(disk.written.lock().unwrap().is_empty());
        disk.open();
        // The quit waits for the write under way and everything waiting.
        writer.flush();
        assert_eq!(
            *disk.written.lock().unwrap(),
            [
                ("a.json".to_string(), 1),
                ("a.json".to_string(), 3),
                ("b.json".to_string(), 7)
            ],
            "2 was replaced before it was written"
        );
        assert_eq!(writer.waiting(&a), None);
    }

    #[test]
    fn written_at_once_until_the_app_asks_for_the_background() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("x.json");
        write_file(&path, b"{}\n".to_vec()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"{}\n");
        assert_eq!(read_file(&path).unwrap(), b"{}\n");
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["x.json"], "no temp file is left");
    }
}
