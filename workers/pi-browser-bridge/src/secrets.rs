use std::{
    fs::{self, File},
    io::{self, IsTerminal, Read, Write},
    path::Path,
};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[cfg(unix)]
use ring::aead::UnboundKey;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, MAX_TAG_LEN, NONCE_LEN, Nonce};
use zeroize::Zeroizing;

use crate::Result;

#[cfg(unix)]
const KEY_BYTES: usize = 32;
const SECRET_LIMIT: usize = 64 * 1024;
const MAGIC: &[u8] = b"RecallOS credential\0";
const VERSION: u8 = 1;
const HEADER_LEN: usize = MAGIC.len() + 1;
const ENVELOPE_LIMIT: usize = HEADER_LEN + NONCE_LEN + SECRET_LIMIT + MAX_TAG_LEN;

pub struct Secrets(Option<LessSafeKey>);

impl Secrets {
    pub fn open(key_file: Option<&Path>) -> Result<Self> {
        Ok(Self(key_file.map(load_key).transpose()?))
    }

    pub fn encrypted(&self) -> bool {
        self.0.is_some()
    }

    pub fn read(&self, path: &Path) -> Result<String> {
        let limit = if self.encrypted() {
            ENVELOPE_LIMIT
        } else {
            SECRET_LIMIT
        };
        let mut bytes = read_file(path, limit)?;
        let plaintext = match &self.0 {
            Some(key) => decrypt(key, &mut bytes)?,
            None => &bytes,
        };
        Ok(secret_text(plaintext)?.to_owned())
    }

    pub fn write(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        let value = secret_text(bytes)?.as_bytes();
        match &self.0 {
            Some(key) => write_private(path, &encrypt(key, value)?),
            None => write_private(path, value),
        }
    }

    pub fn import(&self, path: &Path) -> Result<()> {
        self.require_encryption()?;
        let stdin = io::stdin();
        if stdin.is_terminal() {
            return Err("Supply the credential through private, redirected standard input".into());
        }
        let bytes = read_bounded(stdin.lock(), SECRET_LIMIT)?;
        self.write(path, &bytes)
    }

    pub fn migrate(&self, path: &Path) -> Result<()> {
        let key = self.require_encryption()?;
        if !fs::symlink_metadata(path)?.is_file() {
            return Err("Credential migration requires a regular file".into());
        }
        let mut bytes = read_file(path, ENVELOPE_LIMIT)?;
        if bytes.starts_with(MAGIC) {
            secret_text(decrypt(key, &mut bytes)?)?;
            return Ok(());
        }
        self.write(path, &bytes)
    }

    fn require_encryption(&self) -> Result<&LessSafeKey> {
        self.0
            .as_ref()
            .ok_or_else(|| "Set credential_key_file in the worker config first".into())
    }
}

#[cfg(unix)]
pub fn generate_key(path: &Path) -> Result<()> {
    let mut key = Zeroizing::new([0; KEY_BYTES]);
    getrandom::fill(key.as_mut()).map_err(|_| "Secure randomness is unavailable")?;
    persist_private(path, key.as_ref(), false)
}

#[cfg(not(unix))]
pub fn generate_key(_path: &Path) -> Result<()> {
    Err("Encrypted credential files require Unix file permissions".into())
}

#[cfg(unix)]
fn load_key(path: &Path) -> Result<LessSafeKey> {
    let file = File::open(path).map_err(|_| "Credential master key is missing or unreadable")?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o7777 != 0o600 {
        return Err("Credential master key must be a regular file with mode 0600".into());
    }
    let raw = read_bounded(file, KEY_BYTES)
        .map_err(|_| "Credential master key must contain 32 raw bytes")?;
    let key = UnboundKey::new(&AES_256_GCM, &raw)
        .map_err(|_| "Credential master key must contain 32 raw bytes")?;
    Ok(LessSafeKey::new(key))
}

#[cfg(not(unix))]
fn load_key(_path: &Path) -> Result<LessSafeKey> {
    Err("Encrypted credential files require Unix file permissions".into())
}

fn encrypt(key: &LessSafeKey, plaintext: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|_| "Secure randomness is unavailable")?;
    let mut envelope =
        Vec::with_capacity(HEADER_LEN + NONCE_LEN + plaintext.len() + AES_256_GCM.tag_len());
    envelope.extend_from_slice(MAGIC);
    envelope.push(VERSION);
    envelope.extend_from_slice(&nonce);
    let mut payload = Zeroizing::new(plaintext.to_vec());
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(&envelope[..HEADER_LEN]),
        &mut *payload,
    )
    .map_err(|_| "Could not encrypt credential")?;
    envelope.extend_from_slice(&payload);
    Ok(envelope)
}

fn decrypt<'a>(key: &LessSafeKey, envelope: &'a mut [u8]) -> Result<&'a [u8]> {
    if envelope.len() < HEADER_LEN + NONCE_LEN + AES_256_GCM.tag_len()
        || !envelope.starts_with(MAGIC)
        || envelope[MAGIC.len()] != VERSION
    {
        return Err("Credential file has an invalid encrypted envelope".into());
    }
    let (header, rest) = envelope.split_at_mut(HEADER_LEN);
    let (nonce, payload) = rest.split_at_mut(NONCE_LEN);
    let nonce = Nonce::try_assume_unique_for_key(nonce)
        .map_err(|_| "Credential file has an invalid encrypted envelope")?;
    key.open_in_place(nonce, Aad::from(header), payload)
        .map(|value| &*value)
        .map_err(|_| "Credential authentication failed. Check the key and credential file.".into())
}

fn secret_text(bytes: &[u8]) -> Result<&str> {
    if bytes.len() > SECRET_LIMIT {
        return Err("Credential exceeds 64 KiB".into());
    }
    let value = std::str::from_utf8(bytes)
        .map_err(|_| "Credential file contains an invalid value")?
        .trim();
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err("Credential file contains an invalid value".into());
    }
    Ok(value)
}

fn read_file(path: &Path, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    let file = File::open(path).map_err(|_| "Credential file is missing or unreadable")?;
    read_bounded(file, limit)
}

fn read_bounded(reader: impl Read, limit: usize) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    reader.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("Credential input exceeds its size limit".into());
    }
    Ok(bytes)
}

pub fn write_private(path: &Path, value: &[u8]) -> Result<()> {
    persist_private(path, value, true)
}

fn persist_private(path: &Path, value: &[u8], replace: bool) -> Result<()> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    #[cfg(unix)]
    temporary
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    temporary.write_all(value)?;
    temporary.as_file().sync_all()?;
    if replace {
        temporary.persist(path).map_err(|error| error.error)?;
    } else {
        temporary
            .persist_noclobber(path)
            .map_err(|error| error.error)?;
    }
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    Ok(())
}
