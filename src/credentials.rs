//! API keys saved with `kestrel auth login`.
//!
//! Keys go into the operating system's credential store, on a Mac all into one entry (see
//! `together`). `credentials.json` in the user's config directory records which keys exist, so nothing else has to open the store to find out, and holds
//! the key itself only when no store is available. Each key is tied to the endpoint it was saved
//! for and is never offered to another one.

use crate::llm::capabilities::ProviderKind;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const SERVICE: &str = "kestrel";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Location {
    Os,
    File,
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    location: Location,
    provider: String,
    base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    /// The user has chosen another sign-in to the same provider since.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    is_put_aside: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    #[serde(default)]
    keys: BTreeMap<String, Record>,
}

/// A saved key, described without revealing it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SavedKey {
    pub provider: String,
    pub base_url: String,
    pub location: String,
}

/// The name a provider's key is saved under, or `None` if the provider uses no key. Both OpenAI
/// APIs take the same key.
pub fn account(provider: ProviderKind) -> Option<&'static str> {
    match provider {
        ProviderKind::Ollama | ProviderKind::Command | ProviderKind::Mock => None,
        ProviderKind::OpenAiResponses => Some(ProviderKind::OpenAi.as_str()),
        other => Some(other.as_str()),
    }
}

/// True if both kinds talk to the same company with the same key.
pub fn same_provider(a: ProviderKind, b: ProviderKind) -> bool {
    a == b || (account(a).is_some() && account(a) == account(b))
}

fn entry_name(account: &str, base_url: &str) -> String {
    format!("{account}@{}", base_url.trim_end_matches('/'))
}

pub fn index_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("kestrel").join("credentials.json"))
}

fn read_index(path: &Path) -> Result<Index> {
    match std::fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str(&raw)
            .with_context(|| format!("{} is damaged; fix or remove it", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Index::default()),
        Err(e) => Err(e).with_context(|| format!("failed reading {}", path.display())),
    }
}

fn write_index(path: &Path, index: &Index) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    write_private(path, &serde_json::to_string_pretty(index)?)
        .with_context(|| format!("failed writing {}", path.display()))
}

/// Replaces `path` in one step with a file only its owner can read.
fn write_private(path: &Path, data: &str) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(&tmp)
        .and_then(|mut f| f.write_all(data.as_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&tmp, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
}

/// Keys already read by this process, so the store is asked at most once for each.
fn cache() -> &'static Mutex<BTreeMap<String, String>> {
    static CACHE: OnceLock<Mutex<BTreeMap<String, String>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cache_name(path: &Path, entry: &str) -> String {
    format!("{}\0{entry}", path.display())
}

/// Held while the store is opened, as the system may ask the user: one question at a time.
static OPENING: Mutex<()> = Mutex::new(());

/// Why saved keys could not be read when they were last needed, and when that was.
static PROBLEMS: Mutex<BTreeMap<String, (Instant, String)>> = Mutex::new(BTreeMap::new());

/// Whether the program has a window, so that somebody can answer the system.
static HAS_WINDOW: AtomicBool = AtomicBool::new(false);

/// When the user last did something that needs a key. See [`ask_again`].
static ASKED_FOR: Mutex<Option<Instant>> = Mutex::new(None);

/// Call this when the user does something that needs a key, such as sending a message. Until then, a
/// key that could not be read counts as not readable, so that the system does not ask again and
/// again after a no.
pub(crate) fn ask_again() {
    *ASKED_FOR.lock().unwrap() = Some(Instant::now());
}

/// Lets the system ask the user for permission to read a saved key. For a program with a window:
/// without this, only one in a terminal lets it ask, as the question would wait for ever where
/// nobody sees it.
pub fn let_system_ask() {
    HAS_WINDOW.store(true, Ordering::Relaxed);
}

/// Why the key saved for this endpoint could not be read when it was last needed, without opening
/// the credential store.
pub(crate) fn problem_for(account: &str, base_url: &str) -> Option<String> {
    let name = cache_name(&index_path()?, &entry_name(account, base_url));
    let problems = PROBLEMS.lock().unwrap();
    problems.get(&name).map(|(_, problem)| problem.clone())
}

fn needs_account(provider: ProviderKind) -> Result<&'static str> {
    account(provider).with_context(|| format!("provider '{provider}' does not use an API key"))
}

/// Saves a key for one provider endpoint and says where it went.
pub fn save(provider: ProviderKind, base_url: &str, key: &str) -> Result<SavedKey> {
    save_for(needs_account(provider)?, base_url, key)
}

/// Like [`save`], for something that is not a model provider.
pub(crate) fn save_for(account: &str, base_url: &str, key: &str) -> Result<SavedKey> {
    let path = index_path().context("no user config directory on this system")?;
    let _lock = lock_file(INDEX_LOCK)?;
    let mut index = read_index(&path)?;
    let entry = entry_name(account, base_url);
    // Only the real environment: a workspace `.env` must not decide where keys are written.
    let file_only = std::env::var("KESTREL_CREDENTIAL_STORE").is_ok_and(|v| v == "file");
    let location = if !file_only && os_store::set(&entry, key).is_ok() {
        Location::Os
    } else {
        Location::File
    };
    let record = Record {
        location,
        provider: account.to_string(),
        base_url: base_url.trim_end_matches('/').to_string(),
        key: (location == Location::File).then(|| key.to_string()),
        is_put_aside: false,
    };
    let saved = describe(&record, &path);
    let previous = index.keys.insert(entry.clone(), record);
    write_index(&path, &index)?;
    if location == Location::File && previous.is_some_and(|r| r.location == Location::Os) {
        let _ = os_store::delete(&entry);
    }
    let name = cache_name(&path, &entry);
    PROBLEMS.lock().unwrap().remove(&name);
    cache().lock().unwrap().insert(name, key.to_string());
    Ok(saved)
}

/// Keeps a saved key without using it, or uses it again. Returns whether there is one.
pub(crate) fn put_aside(provider: ProviderKind, base_url: &str, aside: bool) -> Result<bool> {
    let path = index_path().context("no user config directory on this system")?;
    let _lock = lock_file(INDEX_LOCK)?;
    let mut index = read_index(&path)?;
    let entry = entry_name(needs_account(provider)?, base_url);
    let Some(record) = index.keys.get_mut(&entry) else {
        return Ok(false);
    };
    if record.is_put_aside != aside {
        record.is_put_aside = aside;
        write_index(&path, &index)?;
    }
    Ok(true)
}

pub(crate) fn is_put_aside(provider: ProviderKind, base_url: &str) -> bool {
    let index = index_path().and_then(|path| read_index(&path).ok());
    let entry = account(provider).map(|account| entry_name(account, base_url));
    index
        .zip(entry)
        .and_then(|(index, entry)| Some(index.keys.get(&entry)?.is_put_aside))
        .unwrap_or(false)
}

/// Removes every key saved for a provider, or only the one for `base_url`.
pub fn remove(provider: ProviderKind, base_url: Option<&str>) -> Result<Vec<SavedKey>> {
    remove_for(needs_account(provider)?, base_url)
}

pub(crate) fn remove_for(account: &str, base_url: Option<&str>) -> Result<Vec<SavedKey>> {
    let path = index_path().context("no user config directory on this system")?;
    let _lock = lock_file(INDEX_LOCK)?;
    let mut index = read_index(&path)?;
    let doomed: Vec<String> = index
        .keys
        .iter()
        .filter(|(name, r)| {
            r.provider == account && base_url.is_none_or(|b| **name == entry_name(account, b))
        })
        .map(|(name, _)| name.clone())
        .collect();
    let mut removed = Vec::new();
    for name in doomed {
        let record = index.keys[&name].clone();
        if record.location == Location::Os {
            os_store::delete(&name)
                .with_context(|| format!("could not remove the key from {}", os_store::NAME))?;
        }
        index.keys.remove(&name);
        write_index(&path, &index)?;
        let cached = cache_name(&path, &name);
        PROBLEMS.lock().unwrap().remove(&cached);
        cache().lock().unwrap().remove(&cached);
        removed.push(describe(&record, &path));
    }
    Ok(removed)
}

fn describe(record: &Record, path: &Path) -> SavedKey {
    SavedKey {
        provider: record.provider.clone(),
        base_url: record.base_url.clone(),
        location: match record.location {
            Location::Os => os_store::NAME.to_string(),
            Location::File => path.display().to_string(),
        },
    }
}

/// Lists saved keys without opening the credential store.
pub fn list() -> Result<Vec<SavedKey>> {
    let Some(path) = index_path() else {
        return Ok(Vec::new());
    };
    Ok(read_index(&path)?
        .keys
        .values()
        .map(|r| describe(r, &path))
        .collect())
}

/// Says where the key for this endpoint is saved, without opening the credential store.
pub fn find(provider: ProviderKind, base_url: &str) -> Option<SavedKey> {
    find_for(account(provider)?, base_url)
}

pub(crate) fn find_for(account: &str, base_url: &str) -> Option<SavedKey> {
    let base_url = base_url.trim_end_matches('/');
    list()
        .ok()?
        .into_iter()
        .find(|k| k.provider == account && k.base_url == base_url)
}

/// Reads the key saved for this endpoint. `Ok(None)` means none was saved.
pub fn load(provider: ProviderKind, base_url: &str) -> Result<Option<String>> {
    account(provider).map_or(Ok(None), |account| load_for(account, base_url))
}

pub(crate) fn load_for(account: &str, base_url: &str) -> Result<Option<String>> {
    let Some(path) = index_path() else {
        return Ok(None);
    };
    let entry = entry_name(account, base_url);
    let index = read_index(&path)?;
    let Some(record) = index.keys.get(&entry) else {
        return Ok(None);
    };
    if record.location == Location::File {
        return Ok(record.key.clone());
    }
    let cached = cache_name(&path, &entry);
    if let Some(key) = cache().lock().unwrap().get(&cached) {
        return Ok(Some(key.clone()));
    }
    let asked_for = *ASKED_FOR.lock().unwrap();
    open_once(&cached, asked_for, || {
        let found = os_store::get(&entry)
            .with_context(|| format!("could not read the saved key from {}", os_store::NAME));
        if os_store::ALL_IN_ONE {
            let others = index.keys.iter();
            let others = others.filter(|(name, r)| **name != entry && r.location == Location::Os);
            let others = others.map(|(name, _)| (cache_name(&path, name), name.as_str()));
            note_others(others.collect(), &found);
        }
        found.map(|found| found.key)
    })
    .map(Some)
}

/// A key from the store, and the others that came with it.
struct Found {
    key: String,
    others: BTreeMap<String, String>,
}

#[cfg(not(target_os = "macos"))]
impl Found {
    fn alone(key: String) -> Self {
        let others = BTreeMap::new();
        Self { key, others }
    }
}

/// What opening the one entry says about the other keys in it, so that the system does not ask
/// again for each of them. `others` are the names in the cache and in the entry.
fn note_others(others: Vec<(String, &str)>, found: &Result<Found>) {
    let mut problems = PROBLEMS.lock().unwrap();
    for (cached, name) in others {
        match found {
            Ok(found) => {
                if let Some(key) = found.others.get(name) {
                    problems.remove(&cached);
                    cache().lock().unwrap().insert(cached, key.clone());
                }
            }
            Err(e) if e.is::<together::NotOpened>() => {
                problems.insert(cached, (Instant::now(), format!("{e:#}")));
            }
            Err(_) => {}
        }
    }
}

/// Reads a key from the store. Whoever needs the same key meanwhile gets the same answer, also if
/// the user said no, and the system does not ask again for each of them. Neither does it later,
/// unless the user has done something that needs a key since, which was at `asked_for`.
fn open_once(
    name: &str,
    asked_for: Option<Instant>,
    read: impl FnOnce() -> Result<String>,
) -> Result<String> {
    let since = Instant::now();
    let _turn = OPENING.lock().unwrap();
    if let Some(key) = cache().lock().unwrap().get(name) {
        return Ok(key.clone());
    }
    if let Some((at, problem)) = PROBLEMS.lock().unwrap().get(name) {
        if *at >= since || asked_for.is_none_or(|asked_for| *at >= asked_for) {
            bail!("{problem}");
        }
    }
    let read = read();
    let mut problems = PROBLEMS.lock().unwrap();
    match &read {
        Ok(key) => {
            problems.remove(name);
            cache().lock().unwrap().insert(name.into(), key.clone());
        }
        Err(e) => {
            problems.insert(name.into(), (Instant::now(), format!("{e:#}")));
        }
    }
    read
}

/// Like [`load_for`], but sees what another Kestrel saved since this one last looked.
pub(crate) fn reload_for(account: &str, base_url: &str) -> Result<Option<String>> {
    if let Some(path) = index_path() {
        let cached = cache_name(&path, &entry_name(account, base_url));
        cache().lock().unwrap().remove(&cached);
    }
    load_for(account, base_url)
}

/// Keeps other Kestrels from renewing the same saved key until the returned file is dropped.
pub(crate) fn lock_for(account: &str, base_url: &str) -> Result<std::fs::File> {
    let name = crate::plugins::sha256_hex(entry_name(account, base_url).as_bytes());
    lock_file(&name[..16])
}

/// Held while `credentials.json` is read and written again, or two that save at the same time
/// would lose one of the keys.
const INDEX_LOCK: &str = "index";

/// Held while a settings file is read and written again. Without a place for it, settings can be
/// changed nevertheless.
pub(crate) fn lock_settings() -> Option<std::fs::File> {
    lock_file("settings").ok()
}

fn lock_file(name: &str) -> Result<std::fs::File> {
    let dir = index_path().context("no user config directory on this system")?;
    let dir = dir.with_file_name("locks");
    std::fs::create_dir_all(&dir)?;
    let file = std::fs::File::create(dir.join(name))?;
    file.lock()?;
    Ok(file)
}

/// Keys that a version before 0.10.0 saved can be read by every program on Windows. This saves them
/// again, before the first command runs.
#[cfg(windows)]
pub(crate) fn seal_all() {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        let Some(path) = index_path().filter(|path| path.is_file()) else {
            return;
        };
        let Ok(_lock) = lock_file(INDEX_LOCK) else {
            return;
        };
        let index = read_index(&path).unwrap_or_default();
        let in_store = index
            .keys
            .iter()
            .filter(|(_, r)| r.location == Location::Os);
        for (entry, _) in in_store {
            // One that does not work now is as it was, and says so when it is needed.
            let _ = os_store::seal_old(entry);
        }
    });
}

/// Windows lets every program of the user read what is in its Credential Manager, also a command in
/// the sandbox. So what is kept there is encrypted, for this user and with a secret from a file that
/// the sandbox closes to commands.
#[cfg(windows)]
mod sealed {
    use anyhow::{ensure, Context, Result};
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine;
    use std::ffi::c_void;
    use std::io::Write;
    use std::path::Path;

    const MARK: &str = "kestrel-sealed:";

    /// `DATA_BLOB`
    #[repr(C)]
    struct Blob {
        size: u32,
        data: *mut u8,
    }

    impl Blob {
        fn of(bytes: &[u8]) -> Result<Self> {
            Ok(Self {
                size: u32::try_from(bytes.len())?,
                data: bytes.as_ptr().cast_mut(),
            })
        }
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            data: *const Blob,
            about: *const u16,
            secret: *const Blob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            out: *mut Blob,
        ) -> i32;
        fn CryptUnprotectData(
            data: *const Blob,
            about: *mut *mut u16,
            secret: *const Blob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            out: *mut Blob,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }
    const NEVER_ASK: u32 = 1;

    fn convert(bytes: &[u8], secret: &[u8], seal: bool) -> Result<Vec<u8>> {
        use std::ptr::{null, null_mut};
        let (data, secret) = (Blob::of(bytes)?, Blob::of(secret)?);
        let mut out = Blob {
            size: 0,
            data: null_mut(),
        };
        let (none, flags) = (null_mut(), NEVER_ASK);
        // SAFETY: both functions only read what goes in, which lives until the end. They set `out` to
        // memory that belongs to us from then on, and only if they work.
        unsafe {
            let worked = match seal {
                true => CryptProtectData(&data, null(), &secret, none, none, flags, &mut out),
                false => {
                    CryptUnprotectData(&data, none.cast(), &secret, none, none, flags, &mut out)
                }
            };
            if worked == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let result = std::slice::from_raw_parts(out.data, out.size as usize).to_vec();
            LocalFree(out.data.cast());
            Ok(result)
        }
    }

    /// Makes the secret if there is none. It is closed to commands before anything is in it.
    fn secret(path: &Path, make: bool) -> Result<Vec<u8>> {
        if make && !path.exists() {
            let dir = path.parent().context("no folder")?;
            std::fs::create_dir_all(dir)?;
            let mut bytes = [0u8; 32];
            crate::mcp::oauth::fill_random_bytes(&mut bytes)?;
            let mut new = tempfile_in(dir)?;
            // On a disk that has no such marks, there is no sandbox either.
            let _ = crate::windows_sandbox::close_file(&new.1);
            let written = new.0.write_all(&bytes).and_then(|()| new.0.sync_all());
            // Unlike a rename, this never replaces the one that another Kestrel has just made.
            let linked = std::fs::hard_link(&new.1, path);
            let _ = std::fs::remove_file(&new.1);
            written?;
            if !path.exists() {
                linked?;
            }
        }
        let secret = std::fs::read(path)
            .with_context(|| format!("{} cannot be read; log in again", path.display()))?;
        ensure!(secret.len() == 32, "{} is damaged", path.display());
        Ok(secret)
    }

    fn tempfile_in(dir: &Path) -> Result<(std::fs::File, std::path::PathBuf)> {
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = dir.join(format!("credentials.key-{}-{count}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Ok((std::fs::File::create_new(&path)?, path))
    }

    pub fn seal(secret_file: &Path, value: &str) -> Result<String> {
        let sealed = convert(value.as_bytes(), &secret(secret_file, true)?, true)?;
        Ok(format!("{MARK}{}", STANDARD.encode(sealed)))
    }

    /// `None` if it never was sealed.
    pub fn open(secret_file: &Path, value: &str) -> Result<Option<String>> {
        let Some(sealed) = value.strip_prefix(MARK) else {
            return Ok(None);
        };
        let sealed = STANDARD.decode(sealed).context("it is damaged")?;
        let opened = convert(&sealed, &secret(secret_file, false)?, false)
            .context("it was saved by another user, or its secret has changed; log in again")?;
        Ok(Some(String::from_utf8(opened)?))
    }
}

/// Keeps values that are too long for one entry of the system's store in several.
#[cfg(any(windows, test))]
mod parts {
    use anyhow::{Context, Result};

    /// Windows takes 2560 bytes, and stores two for most characters.
    const MAX_UNITS: usize = 1200;
    const MARK: &str = "kestrel-parts:";

    pub trait Store {
        fn set(&self, entry: &str, value: &str) -> Result<()>;
        fn get(&self, entry: &str) -> Result<String>;
        fn delete(&self, entry: &str) -> Result<()>;
    }

    fn split(value: &str) -> Vec<String> {
        let mut parts = vec![String::new()];
        let mut units = 0;
        for c in value.chars() {
            if units + c.len_utf16() > MAX_UNITS {
                parts.push(String::new());
                units = 0;
            }
            units += c.len_utf16();
            parts.last_mut().unwrap().push(c);
        }
        parts
    }

    /// The entries that hold the parts, if this value only says where they are.
    fn names(entry: &str, value: &str) -> Option<Vec<String>> {
        let (id, count) = value.strip_prefix(MARK)?.split_once(':')?;
        let count: usize = count.parse().ok()?;
        Some((0..count).map(|i| format!("{entry}#{id}.{i}")).collect())
    }

    pub fn set(store: &dyn Store, entry: &str, value: &str) -> Result<()> {
        let old = store.get(entry).ok().and_then(|v| names(entry, &v));
        let parts = split(value);
        let mut new = Vec::new();
        if parts.len() == 1 {
            store.set(entry, value)?;
        } else {
            let id = crate::plugins::sha256_hex(value.as_bytes());
            let mark = format!("{MARK}{}:{}", &id[..8], parts.len());
            new = names(entry, &mark).unwrap_or_default();
            // The parts first, so that the entry never points at something that is not there.
            for (name, part) in new.iter().zip(&parts) {
                store.set(name, part)?;
            }
            store.set(entry, &mark)?;
        }
        for name in old.into_iter().flatten().filter(|n| !new.contains(n)) {
            let _ = store.delete(&name);
        }
        Ok(())
    }

    pub fn get(store: &dyn Store, entry: &str) -> Result<String> {
        let value = store.get(entry)?;
        match names(entry, &value) {
            None => Ok(value),
            Some(names) => names
                .iter()
                .map(|n| store.get(n).context("a part of the saved key is missing"))
                .collect(),
        }
    }

    pub fn delete(store: &dyn Store, entry: &str) -> Result<()> {
        let value = store.get(entry).unwrap_or_default();
        for name in names(entry, &value).into_iter().flatten() {
            store.delete(&name)?;
        }
        store.delete(entry)
    }
}

/// Keeps all keys in one entry of the system's store. macOS asks the user for each entry, and again
/// for each new version of the program, so with one entry it asks for all keys at once.
///
/// Versions before 0.14.0 gave each key an entry of its own. Such a key is moved when it is needed.
/// If one of those versions saves a key again, that one is the newest, and is moved again.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
mod together {
    use super::Found;
    use anyhow::{Context, Result};
    use serde::{Deserialize, Serialize};
    use std::collections::BTreeMap;

    /// The names of the old entries all have an `@`.
    const ALL: &str = "all-keys";
    /// What is left in an old entry that macOS does not let this program remove. An older version
    /// sends it as the key, so that the error of the provider says what to do.
    const MOVED: &str = "moved-by-a-newer-kestrel-please-update";

    pub trait Store {
        /// `None` if there is no such entry. The system may ask the user.
        fn get(&self, entry: &str) -> Result<Option<String>>;
        /// Needs no permission, also for an entry of another version.
        fn set(&self, entry: &str, value: &str) -> Result<()>;
        /// Never asks the user, and fails instead.
        fn delete(&self, entry: &str) -> Result<()>;
        /// When the entry was last changed, or `None` if there is none. Needs no permission.
        fn changed(&self, entry: &str) -> Result<Option<String>>;
        /// Held while the entry is read and written again.
        fn lock(&self) -> Result<Box<dyn std::any::Any>>;
    }

    /// The entry with all keys could not be read, so none of them could, and why.
    #[derive(Debug)]
    pub struct NotOpened(String);

    impl std::fmt::Display for NotOpened {
        fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str(&self.0)
        }
    }

    impl std::error::Error for NotOpened {}

    #[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
    struct Keys {
        #[serde(default)]
        keys: BTreeMap<String, String>,
        /// Old entries that could not be removed, and when they were emptied.
        #[serde(default)]
        moved: BTreeMap<String, String>,
    }

    fn read(store: &dyn Store) -> Result<Keys> {
        let all = store.get(ALL).map_err(|e| NotOpened(format!("{e:#}")))?;
        // If it is damaged, the keys are lost, and the user can save them again.
        Ok(all
            .and_then(|all| serde_json::from_str(&all).ok())
            .unwrap_or_default())
    }

    fn write(store: &dyn Store, keys: &Keys) -> Result<()> {
        store.set(ALL, &serde_json::to_string(keys)?)
    }

    /// Whether an older version has saved this key since it was moved, or it never was.
    fn is_old(store: &dyn Store, all: &Keys, entry: &str) -> Result<bool> {
        let changed = store.changed(entry)?;
        Ok(changed.is_some() && changed.as_ref() != all.moved.get(entry))
    }

    /// Removes an old entry, once its key is in the one with all of them.
    fn clear(store: &dyn Store, all: &mut Keys, entry: &str) -> Result<()> {
        all.moved.remove(entry);
        if store.changed(entry)?.is_some() && store.delete(entry).is_err() {
            store.set(entry, MOVED)?;
            if let Some(changed) = store.changed(entry)? {
                all.moved.insert(entry.into(), changed);
            }
        }
        Ok(())
    }

    /// Puts a key with the others. It is there before its old entry is touched.
    fn put(store: &dyn Store, mut all: Keys, entry: &str, value: &str) -> Result<()> {
        let before = all.clone();
        all.keys.insert(entry.into(), value.into());
        if all != before {
            write(store, &all)?;
        }
        let written = all.clone();
        clear(store, &mut all, entry)?;
        if all != written {
            write(store, &all)?;
        }
        Ok(())
    }

    pub fn set(store: &dyn Store, entry: &str, value: &str) -> Result<()> {
        let _lock = store.lock()?;
        match read(store) {
            Ok(all) => put(store, all, entry, value),
            // Without permission for the others, it gets its own entry, and is moved later.
            Err(_) => store.set(entry, value),
        }
    }

    pub fn get(store: &dyn Store, entry: &str) -> Result<Found> {
        // No other Kestrel changes the keys while an old one is moved, so that each entry has to be
        // opened only once: the system can ask each time.
        let lock = match store.changed(entry)? {
            Some(_) => store.lock().ok(),
            None => None,
        };
        let mut all = read(store)?;
        if is_old(store, &all, entry)? {
            let old = store.get(entry)?.filter(|value| value != MOVED);
            if let Some(key) = old {
                // If it cannot be moved, it works where it is.
                if lock.is_some() {
                    let _ = put(store, all.clone(), entry, &key);
                }
                all.keys.insert(entry.into(), key);
            } else if !all.keys.contains_key(entry) {
                // Another Kestrel has moved it meanwhile.
                all = read(store)?;
            }
        }
        let key = all.keys.remove(entry);
        let key = key.context("it is no longer there; log in again")?;
        // One that an older version saved since is not known yet.
        let is_new = |name: &String| matches!(is_old(store, &all, name), Ok(false));
        let others = all.keys.iter().filter(|(name, _)| is_new(name));
        let others = others.map(|(name, key)| (name.clone(), key.clone()));
        Ok(Found {
            key,
            others: others.collect(),
        })
    }

    pub fn delete(store: &dyn Store, entry: &str) -> Result<()> {
        let _lock = store.lock()?;
        let mut all = read(store)?;
        let before = all.clone();
        all.keys.remove(entry);
        clear(store, &mut all, entry)?;
        if all.keys.is_empty() && all.moved.is_empty() && store.delete(ALL).is_ok() {
            return Ok(());
        }
        if all != before {
            write(store, &all)?;
        }
        Ok(())
    }
}

/// Trims a pasted key and refuses anything that cannot be sent in an HTTP header.
pub fn clean_key(raw: &str) -> Result<String> {
    let key = raw.trim();
    if key.is_empty() {
        bail!("no key was entered");
    }
    if !key.chars().all(|c| c.is_ascii_graphic()) {
        bail!("the key contains spaces or characters that no API key has; copy it again");
    }
    Ok(key.to_string())
}

#[cfg(target_os = "macos")]
mod os_store {
    use super::{together, Found, SERVICE};
    use anyhow::Result;
    use security_framework::base::Error;
    use security_framework::item::{ItemClass, ItemSearchOptions};
    use security_framework::os::macos::keychain::{KeychainUserInteractionLock, SecKeychain};
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };
    use std::io::IsTerminal;
    use std::sync::atomic::Ordering;
    use std::sync::{Mutex, MutexGuard};

    pub const NAME: &str = "macOS Keychain";
    pub const ALL_IN_ONE: bool = true;
    const NOT_FOUND: i32 = -25300;
    const INTERACTION_NOT_ALLOWED: i32 = -25308;
    /// Also for a key that another version of the program saved, when macOS may not ask.
    const AUTH_FAILED: i32 = -25293;
    const CANCELED: i32 = -128;

    /// Whether macOS may ask is one setting for the whole program. So only one at a time changes it,
    /// or the first to finish would let macOS ask while another still counts on it not to.
    static SETTING: Mutex<()> = Mutex::new(());

    /// The fields are dropped in this order.
    pub(super) struct Quiet {
        _setting: Option<KeychainUserInteractionLock>,
        _turn: MutexGuard<'static, ()>,
    }

    /// macOS may ask for permission in a window, for example after an upgrade. With nobody there
    /// to answer it, that would hang, so fail instead.
    pub(super) fn no_prompt_when_unattended() -> Quiet {
        no_prompt_if(!is_attended())
    }

    fn no_prompt_if(quiet: bool) -> Quiet {
        let turn = SETTING.lock().unwrap();
        let setting = quiet.then(SecKeychain::disable_user_interaction);
        Quiet {
            _setting: setting.and_then(Result::ok),
            _turn: turn,
        }
    }

    fn is_attended() -> bool {
        super::HAS_WINDOW.load(Ordering::Relaxed)
            || std::io::stdin().is_terminal()
            || std::io::stderr().is_terminal()
    }

    fn explain(e: Error) -> anyhow::Error {
        explain_to(e, is_attended())
    }

    pub(super) fn explain_to(e: Error, is_attended: bool) -> anyhow::Error {
        match e.code() {
            INTERACTION_NOT_ALLOWED | AUTH_FAILED if !is_attended => anyhow::anyhow!(
                "macOS wants your permission first; run kestrel once in a terminal and choose Always Allow"
            ),
            INTERACTION_NOT_ALLOWED | AUTH_FAILED | CANCELED => anyhow::anyhow!(
                "macOS did not get your permission; try again and choose Always Allow"
            ),
            _ => e.into(),
        }
    }

    /// The entries of one service.
    pub(super) struct Keychain(pub &'static str);

    impl together::Store for Keychain {
        fn get(&self, entry: &str) -> Result<Option<String>> {
            let _guard = no_prompt_when_unattended();
            match get_generic_password(self.0, entry) {
                Ok(bytes) => Ok(Some(String::from_utf8(bytes)?)),
                Err(e) if e.code() == NOT_FOUND => Ok(None),
                Err(e) => Err(explain(e)),
            }
        }

        fn set(&self, entry: &str, value: &str) -> Result<()> {
            let _guard = no_prompt_when_unattended();
            set_generic_password(self.0, entry, value.as_bytes()).map_err(explain)
        }

        fn delete(&self, entry: &str) -> Result<()> {
            let _guard = no_prompt_if(true);
            match delete_generic_password(self.0, entry) {
                Err(e) if e.code() != NOT_FOUND => Err(explain(e)),
                _ => Ok(()),
            }
        }

        fn changed(&self, entry: &str) -> Result<Option<String>> {
            let _guard = no_prompt_if(true);
            let mut search = ItemSearchOptions::new();
            search.class(ItemClass::generic_password());
            search.service(self.0).account(entry);
            search.load_attributes(true).limit(1);
            let found = match search.search() {
                Err(e) if e.code() == NOT_FOUND => return Ok(None),
                found => found.map_err(explain)?,
            };
            let about = found.first().and_then(|found| found.simplify_dict());
            Ok(about.map(|mut about| about.remove("mdat").unwrap_or_default()))
        }

        fn lock(&self) -> Result<Box<dyn std::any::Any>> {
            Ok(Box::new(super::lock_file("keychain")?))
        }
    }

    pub fn set(entry: &str, key: &str) -> Result<()> {
        together::set(&Keychain(SERVICE), entry, key)
    }

    pub fn get(entry: &str) -> Result<Found> {
        together::get(&Keychain(SERVICE), entry)
    }

    pub fn delete(entry: &str) -> Result<()> {
        together::delete(&Keychain(SERVICE), entry)
    }
}

#[cfg(windows)]
mod os_store {
    use super::{parts, sealed, Found, SERVICE};
    use anyhow::{Context, Result};
    use keyring_core::{api::CredentialStoreApi, Entry, Error};

    pub const NAME: &str = "Windows Credential Manager";
    pub const ALL_IN_ONE: bool = false;

    fn open(entry: &str) -> Result<Entry> {
        let store = windows_native_keyring_store::Store::new()?;
        Ok(store.build(SERVICE, entry, None)?)
    }

    struct Manager;

    impl parts::Store for Manager {
        fn set(&self, entry: &str, value: &str) -> Result<()> {
            Ok(open(entry)?.set_password(value)?)
        }

        fn get(&self, entry: &str) -> Result<String> {
            Ok(open(entry)?.get_password()?)
        }

        fn delete(&self, entry: &str) -> Result<()> {
            match open(entry)?.delete_credential() {
                Ok(()) | Err(Error::NoEntry) => Ok(()),
                Err(e) => Err(e.into()),
            }
        }
    }

    fn secret_file() -> Result<std::path::PathBuf> {
        let index = super::index_path().context("no user config directory on this system")?;
        Ok(index.with_extension("key"))
    }

    pub fn set(entry: &str, key: &str) -> Result<()> {
        parts::set(&Manager, entry, &sealed::seal(&secret_file()?, key)?)
    }

    pub fn get(entry: &str) -> Result<Found> {
        let value = parts::get(&Manager, entry)?;
        let key = sealed::open(&secret_file()?, &value)?.unwrap_or(value);
        Ok(Found::alone(key))
    }

    /// Seals what an older version saved.
    pub fn seal_old(entry: &str) -> Result<()> {
        let value = parts::get(&Manager, entry)?;
        match sealed::open(&secret_file()?, &value)? {
            Some(_) => Ok(()),
            None => set(entry, &value),
        }
    }

    pub fn delete(entry: &str) -> Result<()> {
        parts::delete(&Manager, entry)
    }

    #[cfg(test)]
    pub fn raw(entry: &str) -> Result<String> {
        parts::get(&Manager, entry)
    }

    #[cfg(test)]
    pub fn set_raw(entry: &str, value: &str) -> Result<()> {
        parts::set(&Manager, entry, value)
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod os_store {
    use super::{secret_tool, Found};
    use anyhow::Result;

    pub const NAME: &str = "Secret Service keyring";
    pub const ALL_IN_ONE: bool = false;
    const PROGRAM: &str = "secret-tool";

    pub fn set(entry: &str, key: &str) -> Result<()> {
        secret_tool::set(PROGRAM, entry, key)
    }

    pub fn get(entry: &str) -> Result<Found> {
        secret_tool::get(PROGRAM, entry).map(Found::alone)
    }

    pub fn delete(entry: &str) -> Result<()> {
        secret_tool::delete(PROGRAM, entry)
    }
}

/// Secret Service access through libsecret's own command, which avoids a D-Bus stack of over a
/// hundred crates. The key travels over stdin, never in the arguments.
#[cfg(any(test, not(any(target_os = "macos", windows))))]
mod secret_tool {
    use super::SERVICE;
    use anyhow::{bail, Context, Result};
    use std::process::Command;
    use std::time::Duration;

    /// Long enough to type the password that unlocks a keyring.
    const TIMEOUT: Duration = Duration::from_secs(60);

    fn run(program: &str, args: &[&str], stdin: Option<&str>) -> Result<String> {
        let mut cmd = Command::new(program);
        cmd.args(args);
        let out = crate::process::run_captured(cmd, stdin.map(|s| s.as_bytes().to_vec()), TIMEOUT)
            .with_context(|| format!("{program} is not available"))?;
        if out.timed_out {
            bail!("{program} did not answer; is the keyring locked?");
        }
        if !out.success() {
            bail!("{program} failed: {}", out.stderr.trim());
        }
        Ok(out.stdout)
    }

    pub fn set(program: &str, entry: &str, key: &str) -> Result<()> {
        let label = format!("Kestrel API key ({entry})");
        let args = [
            "store", "--label", &label, "service", SERVICE, "account", entry,
        ];
        run(program, &args, Some(key))?;
        // Reports success even when the keyring refused the item on some systems.
        if get(program, entry)? != key {
            bail!("{program} did not keep the key");
        }
        Ok(())
    }

    pub fn get(program: &str, entry: &str) -> Result<String> {
        let out = run(
            program,
            &["lookup", "service", SERVICE, "account", entry],
            None,
        )?;
        let key = out.trim_end_matches('\n');
        if key.is_empty() {
            bail!("it is no longer there; log in again");
        }
        Ok(key.to_string())
    }

    pub fn delete(program: &str, entry: &str) -> Result<()> {
        // Exits with an error when there was nothing to remove.
        if get(program, entry).is_ok() {
            run(
                program,
                &["clear", "service", SERVICE, "account", entry],
                None,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_cleaned_before_use() {
        assert_eq!(clean_key("  sk-abc\n").unwrap(), "sk-abc");
        assert!(clean_key(" \n").is_err());
        assert!(clean_key("sk-abc\r\nX-Evil: 1").is_err());
        assert!(clean_key("sk abc").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_keeps_a_key_and_forgets_it() {
        let entry = format!("test-{}", std::process::id());
        let key = "k".repeat(3000);
        os_store::set(&entry, &key).unwrap();
        let get = || os_store::get(&entry).map(|found| found.key);
        let kept = get();
        // What other programs see there.
        let seen = os_store::raw(&entry).unwrap();
        // One of an older version works, and is sealed later.
        os_store::set_raw(&entry, "made-up").unwrap();
        let old = get();
        os_store::seal_old(&entry).unwrap();
        let (sealed, same) = (os_store::raw(&entry).unwrap(), get());
        os_store::delete(&entry).unwrap();
        assert_eq!(kept.unwrap(), key);
        assert_eq!(
            (old.unwrap(), same.unwrap()),
            ("made-up".into(), "made-up".into())
        );
        for value in [seen, sealed] {
            assert!(value.starts_with("kestrel-sealed:") && !value.contains("kkkk"));
        }
        assert!(os_store::get(&entry).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn what_is_sealed_opens_only_with_its_secret() {
        let dir = tempfile::tempdir().unwrap();
        let (own, other) = (dir.path().join("own"), dir.path().join("other"));
        let value = sealed::seal(&own, "made-up").unwrap();
        assert_eq!(sealed::open(&own, &value).unwrap().unwrap(), "made-up");
        sealed::seal(&other, "x").unwrap();
        assert!(sealed::open(&other, &value).is_err());
        assert!(sealed::open(&dir.path().join("none"), &value).is_err());
        assert!(sealed::open(&own, "plain").unwrap().is_none());
        // Only the two secrets are left.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn long_keys_are_kept_in_parts() {
        #[derive(Default)]
        struct Small(Mutex<BTreeMap<String, String>>);
        impl parts::Store for Small {
            fn set(&self, entry: &str, value: &str) -> Result<()> {
                anyhow::ensure!(value.encode_utf16().count() * 2 <= 2560, "too long");
                self.0.lock().unwrap().insert(entry.into(), value.into());
                Ok(())
            }
            fn get(&self, entry: &str) -> Result<String> {
                self.0.lock().unwrap().get(entry).cloned().context("none")
            }
            fn delete(&self, entry: &str) -> Result<()> {
                self.0.lock().unwrap().remove(entry);
                Ok(())
            }
        }
        let store = Small::default();
        let count = || store.0.lock().unwrap().len();
        for (value, entries) in [
            ("k".repeat(1200), 1),
            ("é𝄞k".repeat(1500), 6),
            ("j".into(), 1),
        ] {
            parts::set(&store, "a", &value).unwrap();
            assert_eq!(parts::get(&store, "a").unwrap(), value);
            assert_eq!(count(), entries);
        }
        parts::set(&store, "a", &"k".repeat(5000)).unwrap();
        parts::delete(&store, "a").unwrap();
        assert_eq!(count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn secret_tool_gets_the_key_over_stdin_only() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("secret-tool");
        let d = dir.path().display();
        std::fs::write(
            &tool,
            format!(
                "#!/bin/sh\necho \"$@\" >> '{d}/args'\ncase $1 in\nstore) cat > '{d}/item';;\nlookup) [ -f '{d}/item' ] && cat '{d}/item';;\nclear) rm '{d}/item';;\nesac\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A process that another test starts right now holds the new file open for a moment, and
        // Linux does not run a file that is open for writing.
        let busy = std::io::ErrorKind::ExecutableFileBusy;
        while matches!(Command::new(&tool).output(), Err(e) if e.kind() == busy) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let tool = tool.to_str().unwrap();

        secret_tool::set(tool, "openai@x", "sk-secret-1").unwrap();
        assert_eq!(secret_tool::get(tool, "openai@x").unwrap(), "sk-secret-1");
        secret_tool::delete(tool, "openai@x").unwrap();
        assert!(secret_tool::get(tool, "openai@x").is_err());
        secret_tool::delete(tool, "openai@x").unwrap();
        let args = std::fs::read_to_string(dir.path().join("args")).unwrap();
        assert!(!args.contains("sk-secret-1"), "{args}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_keychain_that_wants_permission_is_not_called_a_wrong_password() {
        // The second one comes for a key that another version of the program saved, and the third
        // if the user closes the question.
        for code in [-25308, -25293, -128] {
            let error = || security_framework::base::Error::from_code(code);
            let said = os_store::explain_to(error(), true).to_string();
            assert!(said.contains("try again and choose Always Allow"), "{said}");
            let said = os_store::explain_to(error(), false).to_string();
            assert_eq!(said.contains("in a terminal"), code != -128, "{said}");
        }
    }

    /// Uses the real login Keychain under a throwaway name: `cargo test -- --ignored keychain`.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn keychain_round_trip() {
        use together::Store;
        let store = os_store::Keychain("kestrel-selftest");
        // As an older version saved it.
        store.set("old@x", "first").unwrap();
        let moved = together::get(&store, "old@x").map(|found| found.key);
        let is_gone = store.changed("old@x").unwrap().is_none();
        let result = together::set(&store, "new@x", "second")
            .and_then(|()| together::get(&store, "new@x"))
            .map(|found| (found.key, found.others.len()));
        together::delete(&store, "old@x").unwrap();
        together::delete(&store, "new@x").unwrap();
        assert_eq!(moved.unwrap(), "first");
        assert!(is_gone);
        assert_eq!(result.unwrap(), ("second".into(), 1));
        assert!(together::get(&store, "new@x").is_err());
        assert!(store.changed("all-keys").unwrap().is_none());
    }

    /// The value, when it was changed, and which programs may read it.
    type Entry = (String, u32, Vec<&'static str>);

    /// A Keychain as macOS keeps it: another program needs the user's permission to read an entry
    /// or to remove it, but not to overwrite it, which takes the permission from all others.
    #[derive(Default)]
    struct Chain {
        entries: Mutex<BTreeMap<String, Entry>>,
        clock: std::cell::Cell<u32>,
        program: std::cell::Cell<&'static str>,
        answer: std::cell::Cell<Answer>,
        asked: std::cell::Cell<u32>,
    }

    #[derive(Default, Clone, Copy, PartialEq)]
    enum Answer {
        #[default]
        Always,
        Once,
        No,
    }

    impl Chain {
        fn run_as(&self, program: &'static str, answer: Answer) {
            self.program.set(program);
            self.answer.set(answer);
            self.asked.set(0);
        }
        fn names(&self) -> Vec<String> {
            self.entries.lock().unwrap().keys().cloned().collect()
        }
        fn key(&self, entry: &str) -> String {
            together::get(self, entry).unwrap().key
        }
    }

    impl together::Store for Chain {
        fn get(&self, entry: &str) -> Result<Option<String>> {
            let mut entries = self.entries.lock().unwrap();
            let Some((value, _, allowed)) = entries.get_mut(entry) else {
                return Ok(None);
            };
            if !allowed.contains(&self.program.get()) {
                self.asked.set(self.asked.get() + 1);
                match self.answer.get() {
                    Answer::Always => allowed.push(self.program.get()),
                    Answer::Once => {}
                    Answer::No => bail!("the user said no"),
                }
            }
            Ok(Some(value.clone()))
        }
        fn set(&self, entry: &str, value: &str) -> Result<()> {
            self.clock.set(self.clock.get() + 1);
            let mut entries = self.entries.lock().unwrap();
            let program = self.program.get();
            let allowed = match entries.remove(entry) {
                Some((_, _, allowed)) if allowed.contains(&program) => allowed,
                Some(_) => Vec::new(),
                None => vec![program],
            };
            entries.insert(entry.into(), (value.into(), self.clock.get(), allowed));
            Ok(())
        }
        fn delete(&self, entry: &str) -> Result<()> {
            let mut entries = self.entries.lock().unwrap();
            if let Some((_, _, allowed)) = entries.get(entry) {
                anyhow::ensure!(allowed.contains(&self.program.get()), "not allowed");
            }
            entries.remove(entry);
            Ok(())
        }
        fn changed(&self, entry: &str) -> Result<Option<String>> {
            let entries = self.entries.lock().unwrap();
            Ok(entries
                .get(entry)
                .map(|(_, changed, _)| changed.to_string()))
        }
        fn lock(&self) -> Result<Box<dyn std::any::Any>> {
            Ok(Box::new(()))
        }
    }

    /// What a version before 0.14.0 does when it saves keys.
    fn saved_by_old(chain: &Chain, keys: &[(&str, &str)]) {
        chain.run_as("old", Answer::Always);
        for (entry, key) in keys {
            together::Store::set(chain, entry, key).unwrap();
        }
    }

    #[test]
    fn all_keys_move_into_one_entry_that_is_asked_for_once() {
        let chain = Chain::default();
        let old = [("a@x", "1"), ("b@x", "2"), ("c@x", "3")];
        saved_by_old(&chain, &old);
        chain.run_as("new", Answer::Always);
        for _ in 0..2 {
            for (entry, key) in old {
                assert_eq!(chain.key(entry), key);
            }
        }
        // Once for each old entry, and never again.
        assert_eq!(chain.asked.get(), 3);
        assert_eq!(chain.names(), ["all-keys"]);

        chain.run_as("newer", Answer::Always);
        let found = together::get(&chain, "b@x").unwrap();
        assert_eq!(found.key, "2");
        let others = [("a@x", "1"), ("c@x", "3")].map(|(a, b)| (a.into(), b.into()));
        assert_eq!(found.others, others.into());
        together::set(&chain, "d@x", "4").unwrap();
        assert_eq!(chain.key("d@x"), "4");
        assert_eq!(chain.asked.get(), 1);

        // Both versions still have the permission.
        chain.run_as("new", Answer::No);
        assert_eq!(chain.key("d@x"), "4");

        together::delete(&chain, "a@x").unwrap();
        assert!(together::get(&chain, "a@x").is_err());
        assert_eq!(chain.key("c@x"), "3");
        for entry in ["b@x", "c@x", "d@x"] {
            together::delete(&chain, entry).unwrap();
        }
        assert!(chain.names().is_empty());
    }

    #[test]
    fn a_key_is_moved_with_one_question_for_each_entry() {
        let chain = Chain::default();
        chain.run_as("new", Answer::Always);
        together::set(&chain, "a@x", "1").unwrap();
        saved_by_old(&chain, &[("b@x", "2")]);
        // The user allows it this time only.
        chain.run_as("newer", Answer::Once);
        assert_eq!(chain.key("b@x"), "2");
        assert_eq!(chain.asked.get(), 2);
        chain.run_as("newer", Answer::Always);
        assert_eq!(
            (chain.key("a@x"), chain.key("b@x")),
            ("1".into(), "2".into())
        );
    }

    #[test]
    fn an_old_entry_that_cannot_be_removed_is_emptied_and_not_read_again() {
        let chain = Chain::default();
        saved_by_old(&chain, &[("a@x", "secret-1")]);
        chain.run_as("new", Answer::Once);
        assert_eq!(chain.key("a@x"), "secret-1");
        assert_eq!(chain.asked.get(), 1);
        assert_eq!(chain.key("a@x"), "secret-1");
        assert_eq!(chain.asked.get(), 1);
        let left = chain.entries.lock().unwrap()["a@x"].0.clone();
        assert!(left.contains("please-update") && clean_key(&left).is_ok());

        // An older version that saves the key again has the newest one.
        saved_by_old(&chain, &[("a@x", "secret-2"), ("b@x", "b")]);
        chain.run_as("new", Answer::Always);
        let found = together::get(&chain, "b@x").unwrap();
        assert!(!found.others.contains_key("a@x"), "it is not the newest");
        assert_eq!(chain.key("a@x"), "secret-2");
        assert_eq!(chain.names(), ["all-keys"]);

        // Also once it has been removed.
        saved_by_old(&chain, &[("a@x", "secret-3")]);
        chain.run_as("new", Answer::Once);
        together::delete(&chain, "a@x").unwrap();
        assert!(together::get(&chain, "a@x").is_err());
        let entries = chain.entries.lock().unwrap();
        assert!(!entries.values().any(|(value, ..)| value.contains("secret")));
    }

    #[test]
    fn without_permission_nothing_is_lost() {
        let chain = Chain::default();
        saved_by_old(&chain, &[("old@x", "o")]);
        chain.run_as("new", Answer::No);
        let error = together::get(&chain, "old@x").err().unwrap();
        // The others can still be read.
        assert!(!error.is::<together::NotOpened>());
        together::set(&chain, "a@x", "1").unwrap();
        assert_eq!(chain.key("a@x"), "1");

        chain.run_as("newer", Answer::No);
        let error = together::get(&chain, "a@x").err().unwrap();
        let error = error.context("could not read it");
        assert!(error.is::<together::NotOpened>());
        assert_eq!(format!("{error:#}"), "could not read it: the user said no");
        assert!(together::delete(&chain, "a@x").is_err());
        // A key that is saved now is kept, and is the newest later.
        together::set(&chain, "a@x", "2").unwrap();
        together::set(&chain, "b@x", "3").unwrap();
        chain.run_as("newer", Answer::Always);
        for (entry, key) in [("a@x", "2"), ("b@x", "3"), ("old@x", "o")] {
            assert_eq!(chain.key(entry), key);
        }
        assert_eq!(chain.names(), ["all-keys"]);

        // With a damaged entry, the user can save the key again.
        together::Store::set(&chain, "all-keys", "{").unwrap();
        assert!(together::get(&chain, "a@x").is_err());
        together::set(&chain, "a@x", "4").unwrap();
        assert_eq!(chain.key("a@x"), "4");
    }

    #[test]
    fn one_answer_counts_for_all_keys_in_the_entry() {
        let names = || ["note-a", "note-b"].map(|name| (name.to_string(), name));
        let chain = Chain::default();
        chain.run_as("new", Answer::Always);
        together::set(&chain, "note-a", "1").unwrap();
        together::set(&chain, "note-own", "2").unwrap();
        chain.run_as("newer", Answer::No);
        let found = together::get(&chain, "note-own").context("no");
        note_others(names().into(), &found);
        for (name, _) in names() {
            assert!(PROBLEMS.lock().unwrap().contains_key(&name));
        }
        chain.run_as("newer", Answer::Always);
        note_others(names().into(), &together::get(&chain, "note-own"));
        assert!(!PROBLEMS.lock().unwrap().contains_key("note-a"));
        assert_eq!(cache().lock().unwrap()["note-a"], "1");
        // It was not in there.
        assert!(PROBLEMS.lock().unwrap().contains_key("note-b"));
    }

    /// Whether macOS may ask is one setting for the whole program.
    #[cfg(target_os = "macos")]
    #[test]
    fn keys_read_at_the_same_time_keep_macos_from_asking() {
        use security_framework::os::macos::keychain::SecKeychain;
        let readers: Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(|| {
                    (0..500).all(|_| {
                        let _guard = os_store::no_prompt_when_unattended();
                        std::thread::yield_now();
                        !SecKeychain::user_interaction_allowed().unwrap()
                    })
                })
            })
            .collect();
        assert!(readers.into_iter().all(|reader| reader.join().unwrap()));
    }

    #[test]
    fn a_key_is_asked_for_once_however_many_need_it() {
        use std::sync::atomic::AtomicUsize;
        use std::time::Duration;
        for answer in [Some("key"), None] {
            let (name, asked) = (format!("once-{answer:?}"), AtomicUsize::new(0));
            let all_wait = std::sync::Barrier::new(4);
            let read = || {
                asked.fetch_add(1, Ordering::Relaxed);
                // As long as the user takes to answer.
                std::thread::sleep(Duration::from_millis(300));
                answer.map(String::from).context("the user said no")
            };
            std::thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| {
                        all_wait.wait();
                        assert_eq!(open_once(&name, None, read).ok().as_deref(), answer);
                    });
                }
            });
            assert_eq!(asked.load(Ordering::Relaxed), 1, "{answer:?}");
            assert_eq!(
                PROBLEMS.lock().unwrap().contains_key(&name),
                answer.is_none()
            );
            // Nobody asks again by themselves, also not after something that the user did before.
            let before = Instant::now().checked_sub(Duration::from_secs(60));
            for asked_for in [None, before] {
                let again = open_once(&name, asked_for, || panic!("asked again"));
                assert_eq!(again.ok().as_deref(), answer);
            }
            // Later, the user can change their mind.
            let now = Some(Instant::now());
            assert_eq!(open_once(&name, now, || Ok("key".into())).unwrap(), "key");
            assert!(!PROBLEMS.lock().unwrap().contains_key(&name));
        }
    }
}
