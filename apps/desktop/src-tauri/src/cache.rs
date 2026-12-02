use aes_gcm::{
    aead::{Aead, AeadCore, OsRng, Payload},
    Aes256Gcm, KeyInit, Nonce,
};
use hmac::{Hmac, Mac};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use sha2::Sha256;
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const TTL_SECONDS: u64 = 24 * 60 * 60;
const MAX_ENTRY_BYTES: usize = 8 * 1024 * 1024;
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub(crate) struct Cache {
    db: Connection,
    cipher: Aes256Gcm,
    index: Hmac<Sha256>,
}

impl Cache {
    pub fn open(path: &Path, secret: &[u8; 32]) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS cache_scope (
                singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                digest BLOB NOT NULL
            );
            CREATE TABLE IF NOT EXISTS cached_reads (
                request BLOB PRIMARY KEY,
                stored_at INTEGER NOT NULL,
                payload BLOB NOT NULL
            );",
        )?;
        let cipher = Aes256Gcm::new(secret.into());
        let index = <Hmac<Sha256> as Mac>::new_from_slice(secret).expect("valid HMAC key length");
        Ok(Self { db, cipher, index })
    }

    pub fn align_scope(&mut self, scope: &[u8]) -> Result<()> {
        let digest = self.digest(b"scope", scope);
        let tx = self.db.transaction()?;
        let existing: Option<Vec<u8>> = tx
            .query_row(
                "SELECT digest FROM cache_scope WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if existing.as_deref() != Some(digest.as_slice()) {
            tx.execute("DELETE FROM cached_reads", [])?;
            tx.execute(
                "INSERT OR REPLACE INTO cache_scope (singleton, digest) VALUES (1, ?1)",
                [&digest[..]],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn clear(&self) -> Result<()> {
        self.db.execute("DELETE FROM cached_reads", [])?;
        Ok(())
    }

    pub fn write(&mut self, path: &str, data: &Value) -> Result<()> {
        let body = serde_json::to_vec(data)?;
        let key = self.digest(b"request", path.as_bytes());
        if body.len() > MAX_ENTRY_BYTES {
            self.db
                .execute("DELETE FROM cached_reads WHERE request = ?1", [&key[..]])?;
            return Ok(());
        }

        let now = unix_time()?;
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let ciphertext = self
            .cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: &body,
                    aad: &associated_data(&key, now),
                },
            )
            .map_err(|_| "cache encryption failed")?;
        let mut stored = nonce.to_vec();
        stored.extend(ciphertext);
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO cached_reads (request, stored_at, payload) VALUES (?1, ?2, ?3)",
            params![&key[..], now, stored],
        )?;
        tx.execute(
            "DELETE FROM cached_reads WHERE stored_at < ?1 OR request IN (
                SELECT request FROM (
                    SELECT request, sum(length(payload)) OVER (ORDER BY rowid DESC) AS bytes,
                           row_number() OVER (ORDER BY rowid DESC) AS freshness
                    FROM cached_reads
                ) WHERE bytes > ?2 OR freshness > 1024
            )",
            params![now.saturating_sub(TTL_SECONDS), MAX_CACHE_BYTES],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn read(&self, path: &str) -> Result<Option<Value>> {
        let now = unix_time()?;
        let key = self.digest(b"request", path.as_bytes());
        let row: Option<(u64, Vec<u8>)> = self.db.query_row(
            "SELECT stored_at, payload FROM cached_reads WHERE request = ?1 AND stored_at BETWEEN ?2 AND ?3",
            params![&key[..], now.saturating_sub(TTL_SECONDS), now],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?;
        let Some((stored_at, bytes)) = row else {
            return Ok(None);
        };
        let (nonce, ciphertext) = bytes.split_at_checked(12).ok_or("invalid cache entry")?;
        let body = self
            .cipher
            .decrypt(
                Nonce::from_slice(nonce),
                Payload {
                    msg: ciphertext,
                    aad: &associated_data(&key, stored_at),
                },
            )
            .map_err(|_| "cache authentication failed")?;
        Ok(Some(serde_json::from_slice(&body)?))
    }

    fn digest(&self, label: &[u8], value: &[u8]) -> [u8; 32] {
        let mut hasher = self.index.clone();
        hasher.update(label);
        hasher.update(&[0]);
        hasher.update(value);
        hasher.finalize().into_bytes().into()
    }
}

fn associated_data(key: &[u8; 32], stored_at: u64) -> [u8; 40] {
    let mut data = [0; 40];
    data[..32].copy_from_slice(key);
    data[32..].copy_from_slice(&stored_at.to_be_bytes());
    data
}

fn unix_time() -> std::result::Result<u64, std::time::SystemTimeError> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encrypted_cache_is_exact_scoped_and_expiring() {
        let path = tempfile::tempdir().unwrap();
        let path = path.path().join("cached.sqlite3");
        let secret = [1; 32];
        let query = "/v1/graph?domains=personal";
        let data = json!({"private": "personal content never appears in plaintext"});
        {
            let mut cache = Cache::open(&path, &secret).unwrap();
            cache.align_scope(b"personal,school").unwrap();
            cache.write(query, &data).unwrap();
        }
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.windows(15).any(|part| part == b"personal conten"));
        assert!(!bytes
            .windows(query.len())
            .any(|part| part == query.as_bytes()));
        assert!(Cache::open(&path, &[2; 32])
            .unwrap()
            .read(query)
            .unwrap()
            .is_none());
        let mut cache = Cache::open(&path, &secret).unwrap();
        cache.align_scope(b"personal,school").unwrap();
        assert_eq!(cache.read(query).unwrap(), Some(data.clone()));
        assert_eq!(cache.read("/v1/graph?domains=school").unwrap(), None);
        cache.align_scope(b"school").unwrap();
        assert_eq!(cache.read(query).unwrap(), None);
        cache.write(query, &data).unwrap();
        cache
            .db
            .execute("UPDATE cached_reads SET stored_at = 1", [])
            .unwrap();
        assert_eq!(cache.read(query).unwrap(), None);
    }
}
