//! Small atomic JSON document store. All persistence goes through it: changes are written shortly after they happen
//! (debounced), to a temporary file first and then renamed, so a crash never leaves a half-written file.

use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct JsonStore<T> {
    inner: Arc<Inner<T>>,
}
struct Inner<T> {
    file: PathBuf,
    data: Mutex<T>,
    pending: AtomicBool,
    /// One write at a time, so an older state never lands over a newer one.
    io: Mutex<()>,
}

impl<T> Clone for JsonStore<T> {
    fn clone(&self) -> Self {
        Self { inner: self.inner.clone() }
    }
}

impl<T: Serialize + DeserializeOwned + Send + 'static> JsonStore<T> {
    /// Opens `file`: its top-level keys over the defaults (like `{ ...defaults(), ...saved }`).
    pub fn open(file: &Path, defaults: impl FnOnce() -> T) -> Self {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let def = defaults();
        let loaded = std::fs::read_to_string(file).ok().and_then(|raw| {
            let saved: serde_json::Value = serde_json::from_str(&raw).ok()?;
            let mut base = serde_json::to_value(&def).ok()?;
            if let (Some(b), serde_json::Value::Object(s)) = (base.as_object_mut(), saved) {
                for (k, v) in s {
                    b.insert(k, v);
                }
            }
            match serde_json::from_value::<T>(base) {
                Ok(t) => Some(t),
                Err(e) => {
                    eprintln!("[store] {} could not be read ({e}) — starting from defaults (the old file is kept as .bak)", file.display());
                    let _ = std::fs::copy(file, file.with_extension("json.bak"));
                    None
                }
            }
        });
        let fresh = loaded.is_none();
        let s = Self { inner: Arc::new(Inner { file: file.to_path_buf(), data: Mutex::new(loaded.unwrap_or(def)), pending: AtomicBool::new(false), io: Mutex::new(()) }) };
        if fresh {
            s.flush();
        }
        s
    }

    pub fn file(&self) -> &Path {
        &self.inner.file
    }

    /// Read the data.
    pub fn read<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        f(&self.inner.data.lock())
    }
    /// Change the data; it is saved shortly after. Never call other services from inside `f`.
    pub fn write<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let r = f(&mut self.inner.data.lock());
        self.save();
        r
    }
    /// Change the data without scheduling a save (the caller saves).
    pub fn write_quiet<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        f(&mut self.inner.data.lock())
    }

    /// Save soon (coalesces bursts of changes into one write).
    pub fn save(&self) {
        if self.inner.pending.swap(true, Ordering::SeqCst) {
            return;
        }
        match tokio::runtime::Handle::try_current() {
            Ok(h) => {
                let me = self.clone();
                h.spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    me.flush();
                });
            }
            Err(_) => self.flush(),
        }
    }

    /// Write now.
    pub fn flush(&self) {
        if let Err(e) = self.try_flush() {
            eprintln!("[store] can't write {}: {e}", self.inner.file.display());
        }
    }
    /// Write now, and say whether it is on disk (for what must not go on unless it was saved).
    pub fn try_flush(&self) -> std::io::Result<()> {
        let _one = self.inner.io.lock();
        self.inner.pending.store(false, Ordering::SeqCst);
        let json = serde_json::to_vec(&*self.inner.data.lock())?;
        if let Some(dir) = self.inner.file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = PathBuf::from(format!("{}.{}.tmp", self.inner.file.display(), std::process::id()));
        std::fs::write(&tmp, json).and_then(|_| std::fs::rename(&tmp, &self.inner.file))
    }
}
