use crate::watches::WatchSettings;
use aes_gcm::{
    aead::{Aead, AeadCore, OsRng, Payload},
    Aes256Gcm, KeyInit, Nonce,
};
use hmac::{Hmac, Mac};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::Sha256;
use std::path::Path;
use uuid::Uuid;
use zeroize::Zeroizing;

type Result<T> = crate::cache::Result<T>;
pub(crate) type Digest = [u8; 32];

#[derive(Clone, Copy)]
pub(crate) struct Receipt {
    pub path: Digest,
    pub content: Digest,
}

pub(crate) struct WatchStore {
    db: Connection,
    cipher: Aes256Gcm,
    index: Hmac<Sha256>,
    pairing: Uuid,
}

impl WatchStore {
    pub fn open(path: &Path, pairing: Uuid, secret: &[u8; 32]) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE IF NOT EXISTS watches (
                 id TEXT PRIMARY KEY,
                 settings BLOB NOT NULL
             );
             CREATE TABLE IF NOT EXISTS receipts (
                 watch_id TEXT REFERENCES watches(id) ON DELETE CASCADE,
                 path BLOB NOT NULL,
                 content BLOB NOT NULL,
                 PRIMARY KEY (watch_id, path)
             ) WITHOUT ROWID;",
        )?;
        let derive = |label: &[u8]| {
            let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret).expect("valid HMAC key");
            mac.update(label);
            mac.finalize().into_bytes()
        };
        let cipher = Aes256Gcm::new(&derive(b"recallos/watch-settings/v1"));
        let index = <Hmac<Sha256> as Mac>::new_from_slice(&derive(b"recallos/watch-receipts/v1"))
            .expect("valid HMAC key");
        Ok(Self {
            db,
            cipher,
            index,
            pairing,
        })
    }

    pub fn load(&self) -> Result<Vec<WatchSettings>> {
        let mut statement = self.db.prepare("SELECT id, settings FROM watches")?;
        let mut rows = statement.query([])?;
        let mut watches = Vec::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let id = Uuid::parse_str(&id)?;
            let bytes: Vec<u8> = row.get(1)?;
            let (nonce, ciphertext) = bytes.split_at_checked(12).ok_or("invalid watch settings")?;
            let body = Zeroizing::new(
                self.cipher
                    .decrypt(
                        Nonce::from_slice(nonce),
                        Payload {
                            msg: ciphertext,
                            aad: &self.associated_data(id),
                        },
                    )
                    .map_err(|_| "watch settings authentication failed")?,
            );
            let settings: WatchSettings = serde_json::from_slice(&body)?;
            if settings.id != id || !settings.persistent {
                return Err("invalid watch settings".into());
            }
            watches.push(settings);
        }
        Ok(watches)
    }

    pub fn save_all(&self, settings: &[&WatchSettings]) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        for settings in settings {
            let body = Zeroizing::new(serde_json::to_vec(settings)?);
            let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
            let encrypted = self
                .cipher
                .encrypt(
                    &nonce,
                    Payload {
                        msg: &body,
                        aad: &self.associated_data(settings.id),
                    },
                )
                .map_err(|_| "watch settings encryption failed")?;
            let mut bytes = nonce.to_vec();
            bytes.extend(encrypted);
            tx.execute(
                "INSERT INTO watches (id, settings) VALUES (?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET settings=excluded.settings",
                params![settings.id.to_string(), bytes],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove(&self, id: Uuid) -> Result<()> {
        self.db
            .execute("DELETE FROM watches WHERE id = ?1", [id.to_string()])?;
        Ok(())
    }

    pub fn contains(&self, id: Uuid, receipt: &Receipt) -> Result<bool> {
        let path = self.digest(id, b"path", &receipt.path);
        let content = self.digest(id, b"content", &receipt.content);
        let stored: Option<Vec<u8>> = self
            .db
            .prepare_cached("SELECT content FROM receipts WHERE watch_id = ?1 AND path = ?2")?
            .query_row(params![id.to_string(), path], |row| row.get(0))
            .optional()?;
        Ok(stored.as_deref() == Some(content.as_slice()))
    }

    pub fn acknowledge(&self, id: Uuid, receipts: &[Receipt]) -> Result<()> {
        let id_text = id.to_string();
        let tx = self.db.unchecked_transaction()?;
        {
            let mut statement = tx.prepare_cached(
                "INSERT INTO receipts (watch_id, path, content) VALUES (?1, ?2, ?3)
                 ON CONFLICT (watch_id, path) DO UPDATE SET content = excluded.content",
            )?;
            for receipt in receipts {
                statement.execute(params![
                    id_text,
                    self.digest(id, b"path", &receipt.path),
                    self.digest(id, b"content", &receipt.content),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    fn associated_data(&self, id: Uuid) -> [u8; 32] {
        let mut data = [0; 32];
        data[..16].copy_from_slice(self.pairing.as_bytes());
        data[16..].copy_from_slice(id.as_bytes());
        data
    }

    fn digest(&self, id: Uuid, label: &[u8], digest: &Digest) -> Digest {
        let mut mac = self.index.clone();
        mac.update(id.as_bytes());
        mac.update(label);
        mac.update(digest);
        mac.finalize().into_bytes().into()
    }
}
