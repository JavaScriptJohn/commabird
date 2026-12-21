//! API keys live in Windows Credential Manager (Keychain on macOS), never in
//! the settings file and never sent back to the web UI in full.

use parking_lot::Mutex;
use std::collections::HashMap;

use crate::config::APP_ID as SERVICE;

/// Keys already read from the credential store, by provider (`None`: there
/// is none). A dictation asks for its key when it starts and again for every
/// request it sends; on a Mac each ask is a Keychain lookup, on Linux a trip
/// over D-Bus to the secret service, which held up the hotkey and every
/// upload. Every change goes through [`set`] and [`delete`] below, which
/// keep this up to date.
static CACHE: Mutex<Cache> = Mutex::new(Cache { keys: None, changes: 0 });

struct Cache {
    keys: Option<HashMap<String, Option<String>>>,
    /// Counts changes, so a read that was under way while a key changed
    /// doesn't put the old key back.
    changes: u64,
}

fn entry(provider: &str) -> Option<keyring::Entry> {
    secret(&format!("api-key:{provider}"))
}

pub fn get(provider: &str) -> Option<String> {
    let changes = {
        let c = CACHE.lock();
        if let Some(known) = c.keys.as_ref().and_then(|k| k.get(provider)) {
            return known.clone();
        }
        c.changes
    };
    // Read without holding the lock: the store can take a moment.
    let read = entry(provider)?.get_password();
    // Only a clear answer is remembered: a store that's locked or not up
    // yet (Linux just after login) is asked again next time.
    let sure = matches!(read, Ok(_) | Err(keyring::Error::NoEntry));
    let key = read.ok().filter(|k| !k.trim().is_empty());
    let mut c = CACHE.lock();
    if sure && c.changes == changes {
        c.keys.get_or_insert_with(HashMap::new).insert(provider.to_string(), key.clone());
    }
    key
}

pub fn set(provider: &str, key: &str) -> Result<(), String> {
    forget(provider);
    let e = entry(provider).ok_or("Couldn't open the credential store.")?;
    let r = e.set_password(key.trim()).map_err(|e| format!("Couldn't save the key: {e}"));
    // Read back on the next ask, so the store's own answer is what's used.
    forget(provider);
    r
}

pub fn delete(provider: &str) {
    forget(provider);
    if let Some(e) = entry(provider) {
        let _ = e.delete_credential();
    }
    forget(provider);
}

fn forget(provider: &str) {
    let mut c = CACHE.lock();
    c.changes += 1;
    if let Some(k) = c.keys.as_mut() {
        k.remove(provider);
    }
}

/// Other secrets CommaBird keeps, like the account's refresh token.
fn secret(name: &str) -> Option<keyring::Entry> {
    // Even a fake HTTP provider goes through key lookup. Unit tests must
    // never read, prompt for or change the developer's OS credentials.
    #[cfg(test)]
    {
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| keyring::set_default_credential_builder(keyring::mock::default_credential_builder()));
    }
    keyring::Entry::new(SERVICE, name).ok()
}

pub fn get_secret(name: &str) -> Option<String> {
    secret(name)?.get_password().ok().filter(|k| !k.trim().is_empty())
}

pub fn set_secret(name: &str, value: &str) -> Result<(), String> {
    let e = secret(name).ok_or("Couldn't open the credential store.")?;
    e.set_password(value).map_err(|e| format!("Couldn't save your sign-in: {e}"))
}

pub fn delete_secret(name: &str) {
    if let Some(e) = secret(name) {
        let _ = e.delete_credential();
    }
}

pub fn mask(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() <= 8 {
        return "••••".into();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}••••{tail}")
}
