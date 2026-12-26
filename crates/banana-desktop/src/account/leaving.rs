//! The keys the site still has to cancel after a sign-out.

use super::{delete_key, write_key};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use zeroize::Zeroizing;

/// The most keys that wait: one for each sign-out on this PC the site hasn't heard of.
const MOST: usize = 9;

/// Keys the site still has to cancel, the oldest first. They wait in Credential Manager too, so a quit loses none. The
/// account's own thread shares them and takes a key out as soon as the site has cancelled it. So that counts also while
/// Banana ends, when nobody else hears the answer.
#[derive(Clone)]
pub struct Leaving {
    pub target: String,
    keys: Arc<Mutex<Vec<Zeroizing<String>>>>,
}

impl Leaving {
    pub fn new(target: String) -> Self {
        Self {
            target,
            keys: Arc::default(),
        }
    }

    /// Takes over what an earlier run left in Credential Manager.
    pub fn read(&self) {
        if let Ok(Some(saved)) = banana_win32::read_generic_credential(&self.target) {
            *self.lock() = keys_in(&saved);
        }
    }

    pub fn add(&self, key: Zeroizing<String>) {
        let mut keys = self.lock();
        if keys.len() < MOST {
            keys.push(key);
            self.save(&keys);
        }
    }

    /// The site has cancelled `key`, or doesn't know it any more.
    pub fn cancelled(&self, key: &str) {
        let mut keys = self.lock();
        keys.retain(|k| k.as_str() != key);
        self.save(&keys);
    }

    pub fn waits(&self, key: &str) -> bool {
        self.lock().iter().any(|k| k.as_str() == key)
    }

    pub fn first(&self) -> Option<Zeroizing<String>> {
        self.lock().first().cloned()
    }

    pub fn all(&self) -> Vec<Zeroizing<String>> {
        self.lock().clone()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Zeroizing<String>>> {
        self.keys.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, keys: &[Zeroizing<String>]) {
        let _ = if keys.is_empty() {
            delete_key(&self.target).map(|_| ())
        } else {
            write_key(
                &self.target,
                "Banana account sign-out",
                text_of(keys).as_bytes(),
            )
        };
    }
}

/// `keys` as they are saved: one on each line. Up to 0.2.4 there was only ever one.
pub fn text_of(keys: &[Zeroizing<String>]) -> Zeroizing<String> {
    let room = keys.iter().map(|k| k.len() + 1).sum();
    let mut text = Zeroizing::new(String::with_capacity(room));
    for key in keys {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(key);
    }
    text
}

/// The keys in a saved text. A line that can't be one is left out.
pub fn keys_in(saved: &[u8]) -> Vec<Zeroizing<String>> {
    saved
        .split(|b| *b == b'\n')
        .filter(|line| line.len() <= 512 && line.iter().all(u8::is_ascii_graphic))
        .filter_map(|line| std::str::from_utf8(line).ok())
        .filter(|key| !key.is_empty())
        .take(MOST)
        .map(|key| Zeroizing::new(key.to_owned()))
        .collect()
}
