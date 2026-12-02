use crate::transport::{bearer, hub_origin, Error, Result};
use aes_gcm::aead::{rand_core::RngCore, OsRng};
use keyring::{Entry, Error::NoEntry};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

#[derive(Serialize, Deserialize)]
pub(crate) struct Profile {
    pub id: Uuid,
    pub url: String,
    pub token: String,
    pub cache_key: [u8; 32],
}

impl Profile {
    pub fn new(url: String, token: String) -> Self {
        let mut cache_key = [0; 32];
        OsRng.fill_bytes(&mut cache_key);
        Self {
            id: Uuid::new_v4(),
            url,
            token,
            cache_key,
        }
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        self.token.zeroize();
        self.cache_key.zeroize();
    }
}

pub(crate) struct Vault {
    service: String,
}

impl Vault {
    pub fn new(service: String) -> Self {
        Self { service }
    }

    fn entry(&self) -> Result<Entry> {
        if !cfg!(any(target_os = "macos", target_os = "windows")) {
            return Err(Error::new(
                "credential_store",
                "Pairing requires macOS Keychain or Windows Credential Manager.",
            ));
        }
        Entry::new(&self.service, "hub-v1").map_err(|_| unavailable())
    }

    pub fn load(&self) -> Result<Option<Profile>> {
        let secret = match self.entry()?.get_password() {
            Ok(value) => Zeroizing::new(value),
            Err(NoEntry) => return Ok(None),
            Err(_) => return Err(unavailable()),
        };
        let profile: Profile = serde_json::from_str(&secret).map_err(|_| malformed())?;
        hub_origin(&profile.url).map_err(|_| malformed())?;
        bearer(&profile.token).map_err(|_| malformed())?;
        Ok(Some(profile))
    }

    pub fn save(&self, profile: &Profile) -> Result<()> {
        let secret = Zeroizing::new(serde_json::to_string(profile).map_err(|_| malformed())?);
        self.entry()?
            .set_password(&secret)
            .map_err(|_| unavailable())
    }

    pub fn delete(&self) -> Result<()> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(NoEntry) => Ok(()),
            Err(_) => Err(unavailable()),
        }
    }
}

fn unavailable() -> Error {
    Error::new(
        "credential_store",
        "Could not access the operating system credential store.",
    )
}

fn malformed() -> Error {
    Error::new(
        "credential_store",
        "The saved hub credential is invalid. Pair with the hub again.",
    )
}
