//! Persistent browser cookies.
//!
//! [`BrowserCookieStore`] keeps RFC cookie parsing and request matching in
//! `cookie_store`; per-domain atomic encrypted files under `domains/` store
//! the durable jar. Session cookies stay in memory and therefore disappear
//! when a new store is opened.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};

use cookie_store::{
    Cookie as StoredCookie, CookieError, CookieStore as RfcCookieStore, StoreAction,
};
use url::Url;
use worktable::PersistedWorkTable;
use worktable::persistence::PersistenceEngine;
use worktable::prelude::*;
use worktable::worktable;
use zeroize::Zeroizing;

use crate::storage_crypto::StorageCipher;

worktable!(
    name: BrowserCookie,
    version: 2,
    persist: true,
    columns: {
        id: u64 primary_key,
        cookies: String,
    },
);

type CookieKey = (String, String, String);

#[cfg(feature = "reactor-witness")]
pub fn reactor_receipt() -> Arc<blitz_control_protocol::latest::Once<Arc<Result<(), String>>>> {
    type Receipt = Arc<blitz_control_protocol::latest::Once<Arc<Result<(), String>>>>;
    static RECEIPT: std::sync::OnceLock<Receipt> = std::sync::OnceLock::new();
    Arc::clone(RECEIPT.get_or_init(blitz_control_protocol::latest::Once::new))
}

const COOKIE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(25);

type DirtyDomainMap = HashMap<String, Option<Vec<u8>>>;

struct PersistenceCommand {
    dirty: DirtyDomainMap,
    close: bool,
    answer: Arc<blitz_control_protocol::latest::Once<Arc<Result<(), String>>>>,
}

struct PersistenceState {
    pending: Mutex<PendingPersistence>,
    changed: nagoya::sync::Notify,
}

struct PendingPersistence {
    producer: spsc::Producer<Arc<PersistenceCommand>>,
    dirty: DirtyDomainMap,
    generation: u64,
    open: bool,
}

struct PersistenceWork {
    shared: Arc<PersistenceState>,
    domains_dir: PathBuf,
    consumer: Mutex<Option<spsc::Consumer<Arc<PersistenceCommand>>>>,
}

struct CookiePersistence {
    shared: Arc<PersistenceState>,
}

impl CookiePersistence {
    fn start(domains_dir: PathBuf) -> Self {
        let (producer, consumer) = spsc::make(128);
        let shared = Arc::new(PersistenceState {
            pending: Mutex::new(PendingPersistence {
                producer,
                dirty: HashMap::new(),
                generation: 0,
                open: true,
            }),
            changed: nagoya::sync::Notify::new(),
        });
        drop(enqueue_writer(Arc::new(PersistenceWork {
            shared: Arc::clone(&shared),
            domains_dir,
            consumer: Mutex::new(Some(consumer)),
        })));
        Self { shared }
    }

    fn enqueue(&self, updates: Vec<(String, Option<Vec<u8>>)>) -> Result<(), CookieStoreError> {
        if updates.is_empty() {
            return Ok(());
        }
        let mut pending = self
            .shared
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !pending.open {
            return Err(CookieStoreError::Persistence(
                "cookie persistence worker stopped".into(),
            ));
        }
        pending.generation = pending
            .generation
            .checked_add(1)
            .expect("cookie snapshot generation exhausted");
        for (domain_hash, blob) in updates {
            pending.dirty.insert(domain_hash, blob);
        }
        drop(pending);
        self.shared.changed.notify_one();
        Ok(())
    }

    fn request(&self, close: bool) -> Result<Arc<PersistenceCommand>, CookieStoreError> {
        let mut pending = self
            .shared
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !pending.open {
            return Err(CookieStoreError::Persistence(
                "cookie persistence worker stopped".into(),
            ));
        }
        let command = Arc::new(PersistenceCommand {
            dirty: std::mem::take(&mut pending.dirty),
            close,
            answer: blitz_control_protocol::latest::Once::new(),
        });
        if pending.producer.try_push(Arc::clone(&command)).is_some() {
            return Err(CookieStoreError::Persistence(
                "cookie persistence request queue is full".into(),
            ));
        }
        if close {
            pending.open = false;
        }
        drop(pending);
        self.shared.changed.notify_one();
        Ok(command)
    }

    fn request_flush(&self) -> Result<Arc<PersistenceCommand>, CookieStoreError> {
        self.request(false)
    }

    async fn close(self) -> Result<(), CookieStoreError> {
        Self::wait_for_reply(self.request(true)?).await
    }

    async fn wait_for_reply(command: Arc<PersistenceCommand>) -> Result<(), CookieStoreError> {
        let result = command.answer.recv().await.ok_or_else(|| {
            CookieStoreError::Persistence("cookie persistence worker stopped".into())
        })?;
        result
            .as_ref()
            .clone()
            .map_err(CookieStoreError::Persistence)
    }
}

impl Drop for CookiePersistence {
    fn drop(&mut self) {
        self.shared
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .open = false;
        self.shared.changed.notify_one();
    }
}

fn enqueue_writer(work: Arc<PersistenceWork>) -> nagoya::JoinHandle<Arc<PersistenceWork>> {
    nagoya::spawn(async move {
        let consumer = work
            .consumer
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take()
            .expect("one writer owns the ring consumer");
        run_persistence(&work.shared, &work.domains_dir, consumer).await;
        work
    })
}

enum PersistenceAction {
    Command(Arc<PersistenceCommand>),
    Dirty(DirtyDomainMap),
    Debounce(u64),
    Wait,
    Close,
}

async fn run_persistence(
    shared: &PersistenceState,
    domains_dir: &Path,
    consumer: spsc::Consumer<Arc<PersistenceCommand>>,
) {
    let mut first_error = None;
    let mut due_generation = None;
    loop {
        let action = {
            let mut pending = shared
                .pending
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(command) = consumer.try_pop() {
                PersistenceAction::Command(command)
            } else if !pending.dirty.is_empty()
                && (!pending.open || due_generation == Some(pending.generation))
            {
                PersistenceAction::Dirty(std::mem::take(&mut pending.dirty))
            } else if !pending.open {
                PersistenceAction::Close
            } else if !pending.dirty.is_empty() {
                PersistenceAction::Debounce(pending.generation)
            } else {
                PersistenceAction::Wait
            }
        };
        match action {
            PersistenceAction::Command(command) => {
                if !command.dirty.is_empty()
                    && first_error.is_none()
                    && let Err(error) = write_domain_updates(domains_dir, &command.dirty)
                {
                    first_error = Some(error);
                }
                let result = first_error.clone().map_or(Ok(()), Err);
                command.answer.fill(Arc::new(result));
                due_generation = None;
                if command.close {
                    return;
                }
            }
            PersistenceAction::Dirty(dirty) => {
                if first_error.is_none()
                    && let Err(error) = write_domain_updates(domains_dir, &dirty)
                {
                    first_error = Some(error);
                }
                due_generation = None;
            }
            PersistenceAction::Debounce(generation) => {
                due_generation = nagoya::timeout(COOKIE_DEBOUNCE, shared.changed.notified())
                    .await
                    .err()
                    .map(|_| generation);
            }
            PersistenceAction::Wait => shared.changed.notified().await,
            PersistenceAction::Close => return,
        }
    }
}

/// The profile directory shared by the window, captures and the inspection
/// host.
///
/// `CHUZZ_PROFILE_DIR` gives isolated runs a profile without changing the
/// user's browser state.  Ordinary launches use the platform's application
/// data location.
pub fn profile_directory() -> std::path::PathBuf {
    if let Some(directories) = crate::sandbox::directories() {
        return directories.profile.clone();
    }
    if let Some(path) = std::env::var_os("CHUZZ_PROFILE_DIR") {
        return path.into();
    }

    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return std::path::PathBuf::from(home).join("Library/Application Support/ai.chuzz.browser");
    }

    #[cfg(target_os = "windows")]
    if let Some(data) = std::env::var_os("APPDATA") {
        return std::path::PathBuf::from(data).join("ai.chuzz.browser");
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(data) = std::env::var_os("XDG_DATA_HOME") {
            return std::path::PathBuf::from(data).join("ai.chuzz.browser");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return std::path::PathBuf::from(home).join(".local/share/ai.chuzz.browser");
        }
    }

    std::env::temp_dir().join("ai.chuzz.browser")
}

/// Counts response cookie fields that were accepted or ignored.
///
/// Browsers ignore an invalid `Set-Cookie` field without rejecting the whole
/// response, so individual parse and policy failures are reported as a count.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StoreReport {
    pub accepted: usize,
    pub rejected: usize,
}

/// Per-domain cookie count and byte size for bloat visibility and pruning.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainCookieUsage {
    pub domain: String,
    pub count: usize,
    pub bytes: usize,
}

/// A cookie codec or persistence error.
#[derive(Debug)]
pub enum CookieStoreError {
    Open(String),
    Codec(serde_json::Error),
    Table(WorkTableError),
    Persistence(String),
}

impl fmt::Display for CookieStoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open(error) => write!(formatter, "could not open cookie store: {error}"),
            Self::Codec(error) => write!(formatter, "could not encode cookie snapshot: {error}"),
            Self::Table(error) => write!(formatter, "cookie table mutation failed: {error}"),
            Self::Persistence(error) => {
                write!(formatter, "cookie persistence worker failed: {error}")
            }
        }
    }
}

impl std::error::Error for CookieStoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Codec(error) => Some(error),
            Self::Table(error) => Some(error),
            Self::Open(_) | Self::Persistence(_) => None,
        }
    }
}

impl From<serde_json::Error> for CookieStoreError {
    fn from(error: serde_json::Error) -> Self {
        Self::Codec(error)
    }
}

impl From<WorkTableError> for CookieStoreError {
    fn from(error: WorkTableError) -> Self {
        Self::Table(error)
    }
}

/// A browser cookie jar backed by a persisted WorkTable.
///
/// Mutations are serialized through `mutation_gate`, so two response paths
/// cannot commit older state after newer state for the same cookie.  Reads use
/// an ordinary `RwLock` because request construction and `document.cookie`
/// getters are synchronous browser operations.
pub struct BrowserCookieStore {
    persistence: Option<CookiePersistence>,
    cookies: RwLock<RfcCookieStore>,
    cipher: StorageCipher,
    mutation_gate: Mutex<()>,
}

impl Default for BrowserCookieStore {
    /// Builds a process-local cookie jar.  Production profiles should call
    /// [`Self::open`] with their profile directory.
    fn default() -> Self {
        Self {
            persistence: None,
            cookies: RwLock::new(RfcCookieStore::default()),
            cipher: StorageCipher::ephemeral(),
            mutation_gate: Mutex::new(()),
        }
    }
}

impl BrowserCookieStore {
    /// Opens the cookie table below `directory`, creating an empty table when
    /// the directory has no cookie data yet.
    ///
    /// A table that WorkTable cannot load (a torn page, an index that names a
    /// row the data file no longer decodes) must not lock the profile out of
    /// browsing.  It is moved aside as `browser_cookie.corrupt-<unix secs>`
    /// in the same directory, so it can still be inspected, and the jar starts
    /// empty.
    pub async fn open(directory: impl AsRef<Path>) -> Result<Self, CookieStoreError> {
        let directory = directory.as_ref();
        let error = match Self::open_table(directory).await {
            Err(CookieStoreError::Open(error)) => error,
            result => return result,
        };
        let table_name = BrowserCookieWorkTable::name_snake_case().to_string();
        let table_directory = directory.join(&table_name);
        if !table_directory.exists() {
            return Err(CookieStoreError::Open(error));
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let mut aside = directory.join(format!("{table_name}.corrupt-{stamp}"));
        let mut attempt = 1;
        while aside.exists() {
            aside = directory.join(format!("{table_name}.corrupt-{stamp}-{attempt}"));
            attempt += 1;
        }
        std::fs::rename(&table_directory, &aside).map_err(|rename| {
            CookieStoreError::Open(format!(
                "{error}; moving the unreadable table aside also failed: {rename}"
            ))
        })?;
        eprintln!(
            "chuzz: the cookie table was unreadable, moved it to {} and starting empty: {error}",
            aside.display()
        );
        Self::open_table(directory).await
    }

    async fn open_table(directory: &Path) -> Result<Self, CookieStoreError> {
        std::fs::create_dir_all(directory)
            .map_err(|error| CookieStoreError::Open(error.to_string()))?;
        let domains_dir = directory.join("domains");
        std::fs::create_dir_all(&domains_dir)
            .map_err(|error| CookieStoreError::Open(error.to_string()))?;
        let cipher = StorageCipher::for_profile(directory);

        let legacy_table_dir = directory.join(BrowserCookieWorkTable::name_snake_case());
        let loaded = if !is_dir_empty(&domains_dir)? {
            load_domain_files(&domains_dir, &cipher)?
        } else if legacy_table_dir.exists() {
            let legacy_cookies = load_legacy_worktable(directory, &cipher).await?;
            let mut by_domain: HashMap<String, Vec<StoredCookie<'static>>> = HashMap::new();
            for cookie in &legacy_cookies {
                by_domain
                    .entry(cookie_domain_key(cookie))
                    .or_default()
                    .push(cookie.clone());
            }
            for (domain, list) in by_domain {
                let domain_hash = cipher.hash_cookie_domain(&domain);
                let json = Zeroizing::new(serde_json::to_vec(&list)?);
                let encrypted = cipher
                    .encrypt_domain_cookies(&domain_hash, &json)
                    .map_err(CookieStoreError::Open)?;
                write_domain_file_atomic(&domains_dir, &domain_hash, &encrypted)
                    .map_err(CookieStoreError::Open)?;
            }
            let _ = std::fs::remove_dir_all(&legacy_table_dir);
            legacy_cookies
        } else {
            Vec::new()
        };

        let cookies = RfcCookieStore::from_cookies(
            loaded
                .into_iter()
                .map(Ok::<StoredCookie<'static>, std::convert::Infallible>),
            false,
        )
        .unwrap_or_else(|never| match never {});

        Ok(Self {
            persistence: Some(CookiePersistence::start(domains_dir)),
            cookies: RwLock::new(cookies),
            cipher,
            mutation_gate: Mutex::new(()),
        })
    }

    pub(crate) fn cipher(&self) -> StorageCipher {
        self.cipher.clone()
    }

    /// Adds `Set-Cookie` response values received from `url`.
    ///
    /// Invalid fields are ignored independently.  A valid expiry field removes
    /// the matching cookie, and a session cookie replaces any durable value
    /// with an in-memory-only value.
    pub fn add_response_cookies<I, S>(
        &self,
        url: &Url,
        values: I,
    ) -> Result<StoreReport, CookieStoreError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let _mutation = self.lock_mutations();
        let mut report = StoreReport::default();

        let updates = {
            let mut store = self.write_cookies();
            let mut dirty_domains: HashSet<String> = HashSet::new();
            for value in values {
                let Ok(mut cookie) = StoredCookie::parse(value.as_ref().to_owned(), url) else {
                    report.rejected += 1;
                    continue;
                };
                if cookie.name().is_empty()
                    || oversized_cookie(&cookie)
                    || (cookie.secure().unwrap_or(false) && !is_secure_url(url))
                    || !valid_cookie_prefix(&cookie, url)
                    || !enforce_cookie_domain(&mut cookie, url)
                {
                    report.rejected += 1;
                    continue;
                }
                if insecure_secure_cookie_conflict(&store, &cookie, url) {
                    report.rejected += 1;
                    continue;
                }
                let key = cookie_key(&cookie);
                let domain_key = cookie_domain_key(&cookie);

                match store.insert(cookie, url) {
                    Ok(StoreAction::Inserted | StoreAction::UpdatedExisting) => {
                        dirty_domains.insert(domain_key);
                        report.accepted += 1;
                    }
                    Ok(StoreAction::ExpiredExisting) => {
                        store.remove(&key.0, &key.1, &key.2);
                        dirty_domains.insert(domain_key);
                        report.accepted += 1;
                    }
                    Err(CookieError::Expired) => {
                        report.accepted += 1;
                    }
                    Err(_) => {
                        report.rejected += 1;
                    }
                }
            }
            self.encode_dirty_domains(&store, &dirty_domains)?
        };

        if !updates.is_empty() {
            self.enqueue_domain_updates(updates)?;
        }
        Ok(report)
    }

    /// Returns the value for an outgoing HTTP `Cookie` header.
    pub fn cookie_header(&self, url: &Url) -> Option<String> {
        let store = self.read_cookies();
        let mut matches = store.matches(url);
        matches.sort_by(|left, right| {
            right
                .path
                .len()
                .cmp(&left.path.len())
                .then_with(|| left.name().cmp(right.name()))
        });
        let header = matches
            .into_iter()
            .map(|cookie| format!("{}={}", cookie.name(), cookie.value()))
            .collect::<Vec<_>>()
            .join("; ");
        (!header.is_empty()).then_some(header)
    }

    /// Returns the cookies visible through a page's `document.cookie` getter.
    ///
    /// `HttpOnly` cookies still participate in HTTP requests but are omitted
    /// here even for an HTTP(S) page.
    pub fn script_cookies(&self, url: &Url) -> String {
        let store = self.read_cookies();
        let mut matches = store
            .matches(url)
            .into_iter()
            .filter(|cookie| !cookie.http_only().unwrap_or(false))
            .collect::<Vec<_>>();
        matches.sort_by(|left, right| {
            right
                .path
                .len()
                .cmp(&left.path.len())
                .then_with(|| left.name().cmp(right.name()))
        });
        matches
            .into_iter()
            .map(|cookie| format!("{}={}", cookie.name(), cookie.value()))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Applies one `document.cookie` assignment.
    ///
    /// Returns `true` when the assignment was accepted.  Script cannot create
    /// an `HttpOnly` cookie or replace an existing one, and a secure cookie is
    /// ignored on a non-secure page.
    pub fn set_script_cookie(&self, url: &Url, assignment: &str) -> Result<bool, CookieStoreError> {
        let _mutation = self.lock_mutations();
        let Ok(mut cookie) = StoredCookie::parse(assignment.to_owned(), url) else {
            return Ok(false);
        };
        let key = cookie_key(&cookie);

        if cookie.name().is_empty()
            || oversized_cookie(&cookie)
            || cookie.http_only().unwrap_or(false)
            || (cookie.secure().unwrap_or(false) && !is_secure_url(url))
            || !valid_cookie_prefix(&cookie, url)
            || !enforce_cookie_domain(&mut cookie, url)
        {
            return Ok(false);
        }

        let domain_key = cookie_domain_key(&cookie);
        let updates = {
            let mut store = self.write_cookies();
            if store
                .get_any(&key.0, &key.1, &key.2)
                .is_some_and(|existing| existing.http_only().unwrap_or(false))
            {
                return Ok(false);
            }
            if insecure_secure_cookie_conflict(&store, &cookie, url) {
                return Ok(false);
            }
            let mut dirty_domains: HashSet<String> = HashSet::new();
            match store.insert(cookie, url) {
                Ok(StoreAction::Inserted | StoreAction::UpdatedExisting) => {
                    dirty_domains.insert(domain_key);
                }
                Ok(StoreAction::ExpiredExisting) => {
                    store.remove(&key.0, &key.1, &key.2);
                    dirty_domains.insert(domain_key);
                }
                Err(CookieError::Expired) => {}
                Err(_) => return Ok(false),
            }
            self.encode_dirty_domains(&store, &dirty_domains)?
        };

        if !updates.is_empty() {
            self.enqueue_domain_updates(updates)?;
        }
        Ok(true)
    }

    /// Returns per-domain cookie counts and byte sizes, sorted by bytes descending.
    pub fn usage_by_domain(&self) -> Vec<DomainCookieUsage> {
        let store = self.read_cookies();
        let mut by_domain: HashMap<String, (usize, usize)> = HashMap::new();
        for cookie in store.iter_any() {
            let domain = cookie_domain_key(cookie);
            let entry = by_domain.entry(domain).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += cookie.name().len() + cookie.value().len();
        }
        let mut usage: Vec<DomainCookieUsage> = by_domain
            .into_iter()
            .map(|(domain, (count, bytes))| DomainCookieUsage {
                domain,
                count,
                bytes,
            })
            .collect();
        usage.sort_by(|a, b| {
            b.bytes
                .cmp(&a.bytes)
                .then_with(|| b.count.cmp(&a.count))
                .then_with(|| a.domain.cmp(&b.domain))
        });
        usage
    }

    /// Removes all cookies belonging to `domain` and deletes its encrypted file on disk.
    pub fn prune_domain(&self, domain: &str) -> Result<usize, CookieStoreError> {
        let _mutation = self.lock_mutations();
        let target = domain.to_ascii_lowercase();
        let (removed, updates) = {
            let mut store = self.write_cookies();
            let keys: Vec<_> = store
                .iter_any()
                .filter(|cookie| cookie_domain_key(cookie) == target)
                .map(cookie_key)
                .collect();
            let removed = keys.len();
            if removed == 0 {
                return Ok(0);
            }
            for key in keys {
                store.remove(&key.0, &key.1, &key.2);
            }
            let mut dirty = HashSet::new();
            dirty.insert(target);
            (removed, self.encode_dirty_domains(&store, &dirty)?)
        };
        if !updates.is_empty() {
            self.enqueue_domain_updates(updates)?;
        }
        Ok(removed)
    }

    fn encode_dirty_domains(
        &self,
        store: &RfcCookieStore,
        dirty_domains: &HashSet<String>,
    ) -> Result<Vec<(String, Option<Vec<u8>>)>, CookieStoreError> {
        if dirty_domains.is_empty() {
            return Ok(Vec::new());
        }
        let mut updates = Vec::with_capacity(dirty_domains.len());
        for domain in dirty_domains {
            let persistent: Vec<&StoredCookie<'static>> = store
                .iter_any()
                .filter(|c| c.is_persistent() && !c.is_expired() && cookie_domain_key(c) == *domain)
                .collect();
            let domain_hash = self.cipher.hash_cookie_domain(domain);
            if persistent.is_empty() {
                updates.push((domain_hash, None));
            } else {
                let json = Zeroizing::new(serde_json::to_vec(&persistent)?);
                let encrypted = self
                    .cipher
                    .encrypt_domain_cookies(&domain_hash, &json)
                    .map_err(CookieStoreError::Persistence)?;
                updates.push((domain_hash, Some(encrypted)));
            }
        }
        Ok(updates)
    }

    /// Waits for all cookie mutations currently queued by the persistence worker.
    pub async fn flush(&self) -> Result<(), CookieStoreError> {
        let result = {
            let _mutation = self.lock_mutations();
            self.persistence
                .as_ref()
                .map(CookiePersistence::request_flush)
                .transpose()?
        };
        let Some(result) = result else {
            return Ok(());
        };
        CookiePersistence::wait_for_reply(result).await
    }

    /// Stops the persistence worker after draining queued mutations.
    pub async fn close(self) -> Result<(), CookieStoreError> {
        if let Some(persistence) = self.persistence {
            persistence.close().await?;
        }
        Ok(())
    }

    fn enqueue_domain_updates(
        &self,
        updates: Vec<(String, Option<Vec<u8>>)>,
    ) -> Result<(), CookieStoreError> {
        let Some(persistence) = self.persistence.as_ref() else {
            return Ok(());
        };
        persistence.enqueue(updates)
    }

    fn lock_mutations(&self) -> MutexGuard<'_, ()> {
        self.mutation_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn read_cookies(&self) -> RwLockReadGuard<'_, RfcCookieStore> {
        self.cookies
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn write_cookies(&self) -> RwLockWriteGuard<'_, RfcCookieStore> {
        self.cookies
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl blitz_traits::net::CookieJar for BrowserCookieStore {
    fn cookies_header(&self, url: &Url) -> Option<blitz_traits::net::http::HeaderValue> {
        self.cookie_header(url)
            .and_then(|value| blitz_traits::net::http::HeaderValue::from_str(&value).ok())
    }

    fn store_from_response(&self, url: &Url, headers: &blitz_traits::net::http::HeaderMap) {
        let values = headers
            .get_all(blitz_traits::net::http::header::SET_COOKIE)
            .iter()
            .filter_map(|header| header.to_str().ok().map(str::to_owned))
            .collect::<Vec<_>>();
        if let Err(error) = self.add_response_cookies(url, values) {
            eprintln!("chuzz: could not queue response cookies: {error}");
        }
    }
}

/// The jar is stored as consecutive rows of at most this many bytes.
///
/// A worktable row has to fit one data page (about 12 KB), and a whole jar
/// outgrows that after a few sites, so one row per jar failed every flush.
const SNAPSHOT_SLICE: usize = 8 * 1024;

fn snapshot_slices(snapshot: &str) -> Vec<&str> {
    let mut slices = Vec::new();
    let mut rest = snapshot;
    while rest.len() > SNAPSHOT_SLICE {
        let mut end = SNAPSHOT_SLICE;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (slice, tail) = rest.split_at(end);
        slices.push(slice);
        rest = tail;
    }
    slices.push(rest);
    slices
}

fn read_durable_snapshot(table: &BrowserCookieWorkTable) -> String {
    let mut joined = String::new();
    let mut id = 0;
    while let Some(row) = table.select(id) {
        joined.push_str(&row.cookies);
        id += 1;
    }
    joined
}

fn cookie_domain_key(cookie: &StoredCookie<'_>) -> String {
    cookie.domain().unwrap_or_default().to_ascii_lowercase()
}

fn is_dir_empty(dir: &Path) -> Result<bool, CookieStoreError> {
    let mut entries =
        std::fs::read_dir(dir).map_err(|error| CookieStoreError::Open(error.to_string()))?;
    Ok(entries.next().is_none())
}

async fn load_legacy_worktable(
    directory: &Path,
    cipher: &StorageCipher,
) -> Result<Vec<StoredCookie<'static>>, CookieStoreError> {
    let config = DiskConfig::new_with_table_name(
        directory.to_string_lossy().into_owned(),
        BrowserCookieWorkTable::name_snake_case(),
        BrowserCookieWorkTable::version(),
    );
    let engine = BrowserCookiePersistenceEngine::new(config)
        .await
        .map_err(|error| CookieStoreError::Open(format!("{error:#}")))?;
    let table = BrowserCookieWorkTable::load(engine)
        .await
        .map_err(|error| CookieStoreError::Open(format!("{error:#}")))?;
    let joined = read_durable_snapshot(&table);
    let _ = table.close().await;
    if joined.is_empty() {
        return Ok(Vec::new());
    }
    let plaintext = cipher
        .decrypt_cookie_json(&joined)
        .map_err(|error| CookieStoreError::Open(format!("legacy cookies unreadable: {error}")))?;
    let stored: Vec<StoredCookie<'static>> = serde_json::from_slice(&plaintext)
        .map_err(|error| CookieStoreError::Open(format!("legacy cookies unreadable: {error}")))?;
    Ok(stored
        .into_iter()
        .filter(|cookie| cookie.is_persistent() && !cookie.is_expired())
        .collect())
}

fn write_domain_file_atomic(
    domains_dir: &Path,
    domain_hash: &str,
    data: &[u8],
) -> Result<(), String> {
    use std::io::Write as _;
    let tmp_path = domains_dir.join(format!("{domain_hash}.tmp"));
    let bin_path = domains_dir.join(format!("{domain_hash}.bin"));
    let mut file = std::fs::File::create(&tmp_path).map_err(|e| e.to_string())?;
    file.write_all(data).map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    std::fs::rename(&tmp_path, &bin_path).map_err(|e| e.to_string())?;
    Ok(())
}

fn write_domain_updates(domains_dir: &Path, dirty: &DirtyDomainMap) -> Result<(), String> {
    for (domain_hash, maybe_blob) in dirty {
        match maybe_blob {
            Some(blob) => write_domain_file_atomic(domains_dir, domain_hash, blob)?,
            None => {
                let bin_path = domains_dir.join(format!("{domain_hash}.bin"));
                if let Err(error) = std::fs::remove_file(&bin_path)
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(error.to_string());
                }
            }
        }
    }
    Ok(())
}

fn load_domain_files(
    domains_dir: &Path,
    cipher: &StorageCipher,
) -> Result<Vec<StoredCookie<'static>>, CookieStoreError> {
    let mut loaded = Vec::new();
    let entries = std::fs::read_dir(domains_dir)
        .map_err(|error| CookieStoreError::Open(error.to_string()))?;
    for entry in entries {
        let entry = entry.map_err(|error| CookieStoreError::Open(error.to_string()))?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("bin") {
            continue;
        }
        let Some(domain_hash) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let blob =
            std::fs::read(&path).map_err(|error| CookieStoreError::Open(error.to_string()))?;
        let plaintext = match cipher.decrypt_domain_cookies(domain_hash, &blob) {
            Ok(plaintext) => plaintext,
            Err(_) => continue,
        };
        let Ok(stored) = serde_json::from_slice::<Vec<StoredCookie<'static>>>(&plaintext) else {
            continue;
        };
        loaded.extend(
            stored
                .into_iter()
                .filter(|cookie| cookie.is_persistent() && !cookie.is_expired()),
        );
    }
    Ok(loaded)
}

async fn apply_durable_snapshot(
    table: &BrowserCookieWorkTable,
    snapshot: impl AsRef<str>,
) -> Option<String> {
    let slices = snapshot_slices(snapshot.as_ref());
    for (id, slice) in (0u64..).zip(slices.iter()) {
        if let Err(error) = table
            .upsert(BrowserCookieRow {
                id,
                cookies: (*slice).to_owned(),
            })
            .await
        {
            return Some(error.to_string());
        }
    }
    // A shorter jar leaves the previous tail behind; reading stops at the
    // first missing id, so every row after the new end has to go.
    let mut stale = slices.len() as u64;
    while table.select(stale).is_some() {
        if let Err(error) = table.delete(stale).await {
            return Some(error.to_string());
        }
        stale += 1;
    }
    None
}

async fn record_durable_snapshot(
    table: &BrowserCookieWorkTable,
    snapshot: Option<Arc<String>>,
    first_error: &mut Option<String>,
) {
    let Some(snapshot) = snapshot else {
        return;
    };
    if cfg!(feature = "reactor-witness")
        && std::env::var("CHUZZ_REACTOR_DEFECT").as_deref() == Ok("cookie-snapshot-drop")
    {
        return;
    }
    let error = apply_durable_snapshot(table, snapshot.as_str()).await;
    if first_error.is_none() {
        *first_error = error;
    }
    #[cfg(feature = "reactor-witness")]
    {
        let durable = table
            .wait_for_ops()
            .await
            .map_err(|error| error.to_string());
        reactor_receipt().fill(Arc::new(first_error.clone().map_or(durable, Err)));
    }
}

fn insecure_secure_cookie_conflict(
    store: &RfcCookieStore,
    cookie: &StoredCookie<'_>,
    url: &Url,
) -> bool {
    if is_secure_url(url) {
        return false;
    }
    store.iter_any().any(|existing| {
        !existing.is_expired()
            && existing.secure() == Some(true)
            && existing.name() == cookie.name()
            && (existing.domain.matches(url)
                || String::from(&existing.domain) == String::from(&cookie.domain))
    })
}

fn cookie_key(cookie: &StoredCookie<'_>) -> CookieKey {
    (
        String::from(&cookie.domain),
        String::from(&cookie.path),
        cookie.name().to_owned(),
    )
}

fn durable_snapshot(store: &RfcCookieStore) -> Result<String, serde_json::Error> {
    serde_json::to_string(
        &store
            .iter_any()
            .filter(|cookie| cookie.is_persistent() && !cookie.is_expired())
            .collect::<Vec<_>>(),
    )
}

/// RFC 6265bis and every shipping browser cap the name plus value of a cookie
/// at 4096 bytes and ignore the whole Set-Cookie line beyond that.
const MAX_COOKIE_NAME_VALUE: usize = 4096;

fn oversized_cookie(cookie: &StoredCookie<'_>) -> bool {
    cookie.name().len() + cookie.value().len() > MAX_COOKIE_NAME_VALUE
}

fn is_secure_url(url: &Url) -> bool {
    matches!(url.scheme(), "https" | "wss")
}

fn valid_cookie_prefix(cookie: &StoredCookie<'_>, url: &Url) -> bool {
    if cookie.name().starts_with("__Secure-") {
        return cookie.secure() == Some(true) && is_secure_url(url);
    }
    if cookie.name().starts_with("__Host-") {
        return cookie.secure() == Some(true)
            && is_secure_url(url)
            && cookie.domain().is_none()
            && cookie.path() == Some("/");
    }
    true
}

/// Schemeful same-site: both HTTPS (or both HTTP) with the same registrable
/// domain under the compiled public suffix list. An IP or a bare suffix host is
/// its own site.
pub(crate) fn same_site(a: &Url, b: &Url) -> bool {
    fn site(url: &Url) -> Option<String> {
        let host = url.host_str()?.to_ascii_lowercase();
        let site = match url.host() {
            Some(url::Host::Domain(_)) => psl::domain_str(&host).unwrap_or(&host).to_owned(),
            _ => host,
        };
        Some(site)
    }
    a.scheme() == b.scheme()
        && matches!(a.scheme(), "http" | "https")
        && site(a).is_some_and(|site_a| site(b).is_some_and(|site_b| site_a == site_b))
}

/// Reject a Domain attribute naming an ICANN or private public suffix.
///
/// `cookie_store` exposes PSL enforcement but deliberately ships without list
/// data. Chuzz uses the compiled Mozilla list so a response from one site
/// cannot set cookies for every registrable site below the same suffix.
fn enforce_cookie_domain(cookie: &mut StoredCookie<'_>, url: &Url) -> bool {
    let Some(domain) = cookie.domain() else {
        return true;
    };
    let Some(suffix) = psl::suffix(domain.as_bytes()) else {
        return true;
    };
    if suffix.typ().is_none() || !suffix.as_bytes().eq_ignore_ascii_case(domain.as_bytes()) {
        return true;
    }

    // RFC 6265 treats an exact request-host/public-suffix match as host-only.
    let Some(host) = url.host_str() else {
        return false;
    };
    if !host.eq_ignore_ascii_case(domain) {
        return false;
    }
    cookie.domain = cookie_store::CookieDomain::HostOnly(host.to_owned());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(value: &str) -> Url {
        Url::parse(value).expect("test URL parses")
    }

    #[test]
    fn foreign_domain_expiry_cannot_delete_an_existing_cookie() {
        let store = BrowserCookieStore::default();
        let owner = url("https://account.test.example/");
        store
            .add_response_cookies(&owner, ["session=owner; Domain=test.example; Path=/"])
            .expect("owner cookie stored");

        let foreign = url("https://foreign.invalid/");
        let report = store
            .add_response_cookies(
                &foreign,
                ["session=gone; Domain=test.example; Path=/; Max-Age=0"],
            )
            .expect("foreign field checked");

        assert_eq!(
            report,
            StoreReport {
                accepted: 0,
                rejected: 1
            }
        );
        assert_eq!(
            store.cookie_header(&owner),
            Some("session=owner".to_owned())
        );
        assert!(
            !store
                .set_script_cookie(
                    &foreign,
                    "session=gone; Domain=test.example; Path=/; Max-Age=0",
                )
                .expect("foreign script field checked")
        );
        assert_eq!(
            store.cookie_header(&owner),
            Some("session=owner".to_owned())
        );
    }

    #[test]
    fn public_suffix_domain_is_rejected() {
        let store = BrowserCookieStore::default();
        let page = url("https://account.example.com/");
        let report = store
            .add_response_cookies(&page, ["cross_site=bad; Domain=com; Path=/"])
            .expect("response field checked");

        assert_eq!(
            report,
            StoreReport {
                accepted: 0,
                rejected: 1
            }
        );
        assert_eq!(store.cookie_header(&page), None);
    }

    fn scratch_profile(label: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        let directory = std::env::temp_dir().join(format!(
            "chuzz-cookie-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).expect("scratch profile");
        directory
    }

    fn corrupt_copies(directory: &Path) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(directory)
            .expect("profile lists")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("browser_cookie.corrupt-"))
            })
            .collect()
    }

    #[test]
    fn an_unloadable_table_is_moved_aside_and_the_jar_starts_empty() {
        let directory = scratch_profile("corrupt");
        nagoya::block_on(async {
            let store = BrowserCookieStore::open(&directory)
                .await
                .expect("fresh jar");
            store
                .add_response_cookies(
                    &url("https://site.example/"),
                    ["kept=1; Path=/; Max-Age=86400"],
                )
                .expect("cookie stored");
            store.close().await.expect("jar closes");
        });

        let table = directory.join("browser_cookie");
        for entry in std::fs::read_dir(&table).expect("table files") {
            let path = entry.expect("table entry").path();
            let length = std::fs::metadata(&path).expect("table file").len();
            std::fs::write(&path, vec![0xa5; length.max(64) as usize]).expect("corrupt file");
        }

        let reopened = nagoya::block_on(BrowserCookieStore::open(&directory))
            .expect("a corrupt table falls back to an empty jar");
        assert_eq!(reopened.cookie_header(&url("https://site.example/")), None);
        let aside = corrupt_copies(&directory);
        assert_eq!(
            aside.len(),
            1,
            "the unreadable table is kept aside: {aside:?}"
        );

        reopened
            .add_response_cookies(
                &url("https://site.example/"),
                ["fresh=1; Path=/; Max-Age=86400"],
            )
            .expect("the fresh jar accepts cookies");
        nagoya::block_on(reopened.close()).expect("fresh jar closes");
        let again =
            nagoya::block_on(BrowserCookieStore::open(&directory)).expect("fresh jar reopens");
        assert_eq!(
            again
                .cookie_header(&url("https://site.example/"))
                .as_deref(),
            Some("fresh=1")
        );
        nagoya::block_on(again.close()).expect("jar closes");
        let _ = std::fs::remove_dir_all(&directory);
    }

    /// Opens a copy of a real damaged profile named by
    /// `CHUZZ_COOKIE_REPRO_DIR`.  The directory is changed in place, so point it
    /// at a copy, never at the live profile.
    #[test]
    #[ignore = "needs CHUZZ_COOKIE_REPRO_DIR pointing at a copied cookies directory"]
    fn a_copied_damaged_profile_opens_empty() {
        let directory = std::env::var_os("CHUZZ_COOKIE_REPRO_DIR").expect("repro directory");
        let store = nagoya::block_on(BrowserCookieStore::open(&directory)).expect("profile opens");
        nagoya::block_on(store.close()).expect("jar closes");
    }
}
