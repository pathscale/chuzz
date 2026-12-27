//! At-rest encryption for Chuzz profile storage (cookies and HTTP cache).
//!
//! Uses XChaCha20-Poly1305 with HKDF-SHA256 subkey derivation, keyed HMAC-SHA256
//! cache index hashing, and a 32-byte master key stored in macOS Keychain for
//! persistent profiles. Disposable temp directories (`/tmp/`, `/var/folders/`)
//! and environments where Keychain access fails use a fresh CSPRNG ephemeral key.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const COOKIE_PREFIX: &str = "chuzz-enc:v1:";
const FORMAT_VERSION: u8 = 0x01;
const COOKIE_AAD: &[u8] = b"chuzz-cookie-v1";
const COOKIE_DOMAIN_AAD_PREFIX: &[u8] = b"chuzz-cookie-domain-v1:";
const NONCE_LEN: usize = 24;
const KEY_LEN: usize = 32;

#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "ai.chuzz.browser.storage-key";

static PRELOADED_CIPHER: OnceLock<(PathBuf, StorageCipher)> = OnceLock::new();

/// Subkey-derived AEAD cipher suite for profile storage at rest.
#[derive(Clone)]
pub struct StorageCipher {
    cookie_key: Zeroizing<[u8; KEY_LEN]>,
    cache_body_key: Zeroizing<[u8; KEY_LEN]>,
    cache_meta_key: Zeroizing<[u8; KEY_LEN]>,
    cache_index_key: Zeroizing<[u8; KEY_LEN]>,
}

impl StorageCipher {
    /// Preloads the Keychain-backed cipher for `profile_dir` before the process
    /// sandbox locks down Keychain access. Disposable directories are skipped.
    pub fn preload_for_profile(profile_dir: &Path) {
        if is_disposable_dir(profile_dir) {
            return;
        }
        let _ = PRELOADED_CIPHER.get_or_init(|| {
            (
                profile_dir.to_path_buf(),
                Self::for_profile_uncached(profile_dir),
            )
        });
    }

    /// Initializes a cipher for `profile_dir`.
    ///
    /// Persistent profiles reuse the preloaded Keychain-backed cipher (or load
    /// / create a 32-byte master key in macOS Keychain). Disposable temp
    /// directories (`/tmp/`, `/var/folders/`) and any Keychain failure fall
    /// back to a fresh CSPRNG ephemeral key.
    pub fn for_profile(profile_dir: &Path) -> Self {
        if let Some((preloaded_dir, cipher)) = PRELOADED_CIPHER.get()
            && preloaded_dir == profile_dir
        {
            return cipher.clone();
        }
        Self::for_profile_uncached(profile_dir)
    }

    fn for_profile_uncached(profile_dir: &Path) -> Self {
        let master = if is_disposable_dir(profile_dir) {
            random_key()
        } else {
            load_or_create_keychain_key(profile_dir).unwrap_or_else(random_key)
        };
        Self::from_master_key(&master)
    }

    /// Initializes an ephemeral in-memory cipher (used by `Default` / tests).
    pub fn ephemeral() -> Self {
        Self::from_master_key(&random_key())
    }

    fn from_master_key(master: &[u8; KEY_LEN]) -> Self {
        let hk = Hkdf::<Sha256>::new(None, master);
        Self {
            cookie_key: derive_subkey(&hk, b"chuzz-storage-cookie-v1"),
            cache_body_key: derive_subkey(&hk, b"chuzz-storage-cache-body-v1"),
            cache_meta_key: derive_subkey(&hk, b"chuzz-storage-cache-meta-v1"),
            cache_index_key: derive_subkey(&hk, b"chuzz-storage-cache-index-v1"),
        }
    }

    /// Encrypts serialized cookie JSON into `'chuzz-enc:v1:' + base64([0x01][24B nonce][ciphertext+tag])`.
    pub fn encrypt_cookie_json(&self, plaintext: &[u8]) -> Result<String, String> {
        let blob = aead_encrypt(&self.cookie_key, COOKIE_AAD, plaintext)?;
        let mut out = String::with_capacity(COOKIE_PREFIX.len() + blob.len() * 4 / 3 + 4);
        out.push_str(COOKIE_PREFIX);
        BASE64.encode_string(&blob, &mut out);
        Ok(out)
    }

    /// Decrypts a stored cookie snapshot. Transparently accepts legacy plaintext
    /// JSON arrays (`[...]`) for one-time migration on open.
    pub fn decrypt_cookie_json(&self, stored: &str) -> Result<Zeroizing<Vec<u8>>, String> {
        let trimmed = stored.trim();
        if let Some(encoded) = trimmed.strip_prefix(COOKIE_PREFIX) {
            let blob = BASE64
                .decode(encoded)
                .map_err(|error| format!("invalid base64 cookie payload: {error}"))?;
            let plaintext = aead_decrypt(&self.cookie_key, COOKIE_AAD, &blob)?;
            return Ok(Zeroizing::new(plaintext));
        }
        if trimmed.starts_with('[') {
            return Ok(Zeroizing::new(trimmed.as_bytes().to_vec()));
        }
        Err(String::from("unrecognized stored cookie format"))
    }

    /// Returns the hex-encoded HMAC-SHA256 of `domain` using `cookie_key`.
    pub fn hash_cookie_domain(&self, domain: &str) -> String {
        let digest = hmac_sha256(&self.cookie_key, domain.as_bytes());
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }

    /// Encrypts per-domain cookie JSON with XChaCha20-Poly1305 bound to `domain_hash`.
    pub fn encrypt_domain_cookies(
        &self,
        domain_hash: &str,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, String> {
        let mut aad = Vec::with_capacity(COOKIE_DOMAIN_AAD_PREFIX.len() + domain_hash.len());
        aad.extend_from_slice(COOKIE_DOMAIN_AAD_PREFIX);
        aad.extend_from_slice(domain_hash.as_bytes());
        aead_encrypt(&self.cookie_key, &aad, plaintext)
    }

    /// Decrypts per-domain cookie JSON and returns a zeroizing buffer.
    pub fn decrypt_domain_cookies(
        &self,
        domain_hash: &str,
        blob: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, String> {
        let mut aad = Vec::with_capacity(COOKIE_DOMAIN_AAD_PREFIX.len() + domain_hash.len());
        aad.extend_from_slice(COOKIE_DOMAIN_AAD_PREFIX);
        aad.extend_from_slice(domain_hash.as_bytes());
        let plaintext = aead_decrypt(&self.cookie_key, &aad, blob)?;
        Ok(Zeroizing::new(plaintext))
    }
}

impl blitz_net::CacheCipher for StorageCipher {
    fn hash_key(&self, raw_key: &str) -> String {
        let digest = hmac_sha256(&self.cache_index_key, raw_key.as_bytes());
        let mut hex = String::with_capacity(64);
        for byte in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        hex
    }

    fn encrypt(&self, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
        let key = if aad.starts_with(b"chuzz-cache-body-v1:") {
            &self.cache_body_key
        } else {
            &self.cache_meta_key
        };
        aead_encrypt(key, aad, plaintext)
    }

    fn decrypt(&self, aad: &[u8], ciphertext: &[u8]) -> Result<Vec<u8>, String> {
        let key = if aad.starts_with(b"chuzz-cache-body-v1:") {
            &self.cache_body_key
        } else {
            &self.cache_meta_key
        };
        aead_decrypt(key, aad, ciphertext)
    }
}

fn aead_encrypt(key: &[u8; KEY_LEN], aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let mut nonce_bytes = [0u8; NONCE_LEN];
    getrandom::getrandom(&mut nonce_bytes)
        .map_err(|error| format!("CSPRNG failure generating nonce: {error}"))?;
    let cipher = XChaCha20Poly1305::new(key.into());
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad,
            },
        )
        .map_err(|_| String::from("AEAD encryption failed"))?;
    let mut out = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
    out.push(FORMAT_VERSION);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

fn aead_decrypt(key: &[u8; KEY_LEN], aad: &[u8], blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < 1 + NONCE_LEN + 16 {
        return Err(String::from("ciphertext too short"));
    }
    if blob[0] != FORMAT_VERSION {
        return Err(format!("unsupported cipher format version {}", blob[0]));
    }
    let nonce = XNonce::from_slice(&blob[1..1 + NONCE_LEN]);
    let cipher = XChaCha20Poly1305::new(key.into());
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: &blob[1 + NONCE_LEN..],
                aad,
            },
        )
        .map_err(|_| String::from("AEAD authentication failed"))
}

fn derive_subkey(hk: &Hkdf<Sha256>, info: &[u8]) -> Zeroizing<[u8; KEY_LEN]> {
    let mut out = Zeroizing::new([0u8; KEY_LEN]);
    hk.expand(info, &mut *out)
        .expect("32-byte HKDF-SHA256 output is always valid");
    out
}

fn hmac_sha256(key: &[u8; KEY_LEN], msg: &[u8]) -> [u8; 32] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for (i, &b) in key.iter().enumerate() {
        ipad[i] ^= b;
        opad[i] ^= b;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

fn random_key() -> Zeroizing<[u8; KEY_LEN]> {
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    getrandom::getrandom(&mut *key).expect("system CSPRNG must succeed");
    key
}

fn is_disposable_dir(path: &Path) -> bool {
    let text = path.to_string_lossy();
    text.starts_with("/tmp/")
        || text.starts_with("/private/tmp/")
        || text.starts_with("/var/folders/")
        || text.starts_with("/private/var/folders/")
}

#[cfg(target_os = "macos")]
fn load_or_create_keychain_key(profile_dir: &Path) -> Option<Zeroizing<[u8; KEY_LEN]>> {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let mut hasher = Sha256::new();
    hasher.update(profile_dir.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    let mut account = String::from("profile-");
    for byte in &digest[..12] {
        use std::fmt::Write as _;
        let _ = write!(&mut account, "{byte:02x}");
    }

    // Read and write through `/usr/bin/security` so the Keychain item stays in
    // the Apple-signed `apple-tool:` partition. Ad-hoc signed rebuilds of
    // `chuzz-gui` and `chuzz-headless` have a new cdhash every build, which
    // otherwise triggers repeated macOS Keychain authorization dialogs when
    // reading directly via Security.framework.
    if let Ok(output) = Command::new("/usr/bin/security")
        .args([
            "find-generic-password",
            "-s",
            KEYCHAIN_SERVICE,
            "-a",
            &account,
            "-w",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        && output.status.success()
    {
        let text = Zeroizing::new(
            String::from_utf8_lossy(&output.stdout)
                .trim()
                .to_string(),
        );
        if text.len() == KEY_LEN * 2 {
            let mut key = Zeroizing::new([0u8; KEY_LEN]);
            let mut valid = true;
            for (i, slot) in key.iter_mut().enumerate() {
                match u8::from_str_radix(&text[i * 2..i * 2 + 2], 16) {
                    Ok(byte) => *slot = byte,
                    Err(_) => {
                        valid = false;
                        break;
                    }
                }
            }
            if valid {
                return Some(key);
            }
        }
    }

    let key = random_key();
    let mut hex_key = Zeroizing::new(String::with_capacity(KEY_LEN * 2));
    for byte in key.iter() {
        use std::fmt::Write as _;
        let _ = write!(&mut *hex_key, "{byte:02x}");
    }
    let stored = Command::new("/usr/bin/security")
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
        .and_then(|mut child| {
            let mut stdin = child.stdin.take()?;
            let line = Zeroizing::new(format!(
                "add-generic-password -U -s {KEYCHAIN_SERVICE} -a {account} -w {}\n",
                &*hex_key
            ));
            stdin.write_all(line.as_bytes()).ok()?;
            drop(stdin);
            child.wait().ok().filter(|s| s.success())
        })
        .is_some();
    if !stored {
        return None;
    }
    Some(key)
}

#[cfg(not(target_os = "macos"))]
fn load_or_create_keychain_key(_profile_dir: &Path) -> Option<Zeroizing<[u8; KEY_LEN]>> {
    None
}
