use mailbowox_sql::statement;

use super::{
    MailStore,
    messages::{now, text},
};
use crate::{error::CoreError, types::Key};

/// Others' OpenPGP keys and S/MIME certificates, one row for each address one names.
#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
impl MailStore {
    /// A key saved again replaces the earlier copy, with the user IDs it has now.
    pub async fn save_public_keys(&self, keys: Vec<Key>) -> Result<(), CoreError> {
        let mut statements = Vec::new();
        for key in &keys {
            statements.push(statement!(
                "DELETE FROM pgp_keys WHERE fingerprint = ?",
                key.fingerprint.clone()
            ));
            for email in &key.emails {
                statements.push(statement!(
                    "INSERT INTO pgp_keys (fingerprint, email, armored, added_at) VALUES (?, ?, ?, ?)",
                    key.fingerprint.clone(),
                    email.clone(),
                    key.armored.clone(),
                    now()
                ));
            }
        }
        self.exec.batch(statements).await.map(drop)
    }

    pub async fn public_keys(&self) -> Result<Vec<Key>, CoreError> {
        let rows = self
            .rows(statement!(
                "SELECT armored FROM pgp_keys GROUP BY fingerprint ORDER BY MIN(email)"
            ))
            .await?;
        let mut keys = Vec::new();
        for row in &rows {
            keys.extend(crate::read_public_keys(text(row, 0)?.as_bytes().to_vec())?);
        }
        Ok(keys)
    }

    pub async fn delete_public_key(&self, fingerprint: String) -> Result<(), CoreError> {
        self.rows(statement!(
            "DELETE FROM pgp_keys WHERE fingerprint = ?",
            fingerprint
        ))
        .await
        .map(drop)
    }
}

impl MailStore {
    /// Armored, the keys saved for `email`.
    pub(super) async fn public_keys_of(&self, email: &str) -> Result<Vec<String>, CoreError> {
        let rows = self
            .rows(statement!(
                "SELECT armored FROM pgp_keys WHERE email = ?",
                email.to_lowercase()
            ))
            .await?;
        rows.iter()
            .map(|row| text(row, 0).map(str::to_owned))
            .collect()
    }
}
