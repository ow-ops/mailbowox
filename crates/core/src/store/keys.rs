use mailbowox_sql::{Statement, statement};

use super::{
    MailStore,
    messages::{integer, now, text},
};
use crate::{
    compose,
    error::CoreError,
    types::{
        AutocryptSeen, EncryptionPlan, Gossip, Key, Keyring, MessageRef, MessageSummary,
        PreferEncrypt, Recommendation,
    },
};

/// An Autocrypt key older than this, next to newer mail without one, may no
/// longer be its owner's.
const STALE_AUTOCRYPT: i64 = 35 * 24 * 60 * 60;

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

#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
impl MailStore {
    /// What encrypting to `addresses` takes: each one's saved keys and
    /// certificates, else the key its mail announced. `secret` are the sending
    /// account's keys, `own` the public halves of every account's. `mutual`
    /// when the account asks for encryption, `reply` when the message answers
    /// encrypted mail: either can make it the recommendation.
    pub async fn encryption_plan(
        &self,
        secret: Vec<String>,
        own: Vec<String>,
        addresses: Vec<String>,
        mutual: bool,
        reply: bool,
    ) -> Result<EncryptionPlan, CoreError> {
        let own_emails: Vec<String> = own
            .iter()
            .filter_map(|armored| crate::read_public_keys(armored.as_bytes().to_vec()).ok())
            .flatten()
            .flat_map(|key| key.emails)
            .collect();
        let addresses: Vec<String> = addresses.iter().map(|a| a.to_lowercase()).collect();
        let mut public = own;
        let mut each = Vec::new();
        for address in &addresses {
            let saved = self.public_keys_of(address).await?;
            let recommendation = if !saved.is_empty() || own_emails.contains(address) {
                Recommendation::Available
            } else if let Some(peer) = self.autocrypt_peer(address).await? {
                let stale = peer.autocrypt_timestamp + STALE_AUTOCRYPT < peer.last_seen;
                public.push(peer.public_key);
                if stale || peer.gossiped {
                    Recommendation::Discourage
                } else if mutual && peer.prefer == PreferEncrypt::Mutual {
                    Recommendation::Encrypt
                } else {
                    Recommendation::Available
                }
            } else {
                Recommendation::Disable
            };
            public.extend(saved);
            each.push(match recommendation {
                Recommendation::Available | Recommendation::Discourage if reply => {
                    Recommendation::Encrypt
                }
                other => other,
            });
        }
        let keyring = Keyring { secret, public };
        let emails: Vec<&str> = addresses.iter().map(String::as_str).collect();
        let lacking = compose::lacking(&keyring, &emails).ok();
        let recommendation = if each.is_empty() || lacking.as_ref().is_none_or(|l| !l.is_empty()) {
            Recommendation::Disable
        } else {
            combine(&each)
        };
        Ok(EncryptionPlan {
            keyring,
            lacking,
            recommendation,
        })
    }
}

/// Any recipient that can't be encrypted to rules it out, all asking for
/// it settle it, and any whose key may be outdated advises against it.
fn combine(each: &[Recommendation]) -> Recommendation {
    if each.contains(&Recommendation::Disable) {
        Recommendation::Disable
    } else if each.iter().all(|r| *r == Recommendation::Encrypt) {
        Recommendation::Encrypt
    } else if each.contains(&Recommendation::Discourage) {
        Recommendation::Discourage
    } else {
        Recommendation::Available
    }
}

struct Peer {
    last_seen: i64,
    autocrypt_timestamp: i64,
    /// Their own announcement's, else what another's mail gossiped.
    public_key: String,
    gossiped: bool,
    prefer: PreferEncrypt,
}

/// Mail in Junk teaches nothing, and nothing is learned of the account's own
/// addresses: `?1` is the address, `?3` and `?4` the message's account and
/// mailbox.
const LEARNABLE: &str = "NOT EXISTS (SELECT 1 FROM mailboxes WHERE account = ?3 AND name = ?4
                           AND json_extract(mailbox, '$.role') = 'Junk')
                         AND NOT EXISTS (SELECT 1 FROM own_addresses WHERE email = ?1)";

/// What a synced message teaches of its sender's Autocrypt key, after
/// Autocrypt Level 1.
/// A header no older than the last one replaces its key; mail without one
/// only counts as seen.
pub(super) fn learn_autocrypt(
    account: &str,
    mailbox: &str,
    summary: &MessageSummary,
) -> Option<Statement> {
    let email = summary.from.first()?.email.to_lowercase();
    Some(match &summary.autocrypt {
        AutocryptSeen::Ignored => return None,
        AutocryptSeen::Absent { at } => statement!(
            format!(
                "UPDATE autocrypt_peers SET last_seen = MAX(last_seen, ?2)
                 WHERE email = ?1 AND ?2 >= autocrypt_timestamp AND {LEARNABLE}"
            ),
            email,
            *at,
            account,
            mailbox
        ),
        AutocryptSeen::Key {
            at,
            armored,
            prefer,
        } => statement!(
            format!(
                "INSERT INTO autocrypt_peers (email, last_seen, autocrypt_timestamp, public_key, prefer_encrypt)
                 SELECT ?1, ?2, ?2, ?5, ?6
                 WHERE {LEARNABLE}
                 ON CONFLICT (email) DO UPDATE SET
                   last_seen = MAX(last_seen, excluded.last_seen),
                   autocrypt_timestamp = excluded.autocrypt_timestamp,
                   public_key = excluded.public_key,
                   prefer_encrypt = excluded.prefer_encrypt
                 WHERE excluded.autocrypt_timestamp >= autocrypt_timestamp"
            ),
            email,
            *at,
            account,
            mailbox,
            armored.as_str(),
            i64::from(*prefer == PreferEncrypt::Mutual)
        ),
    })
}

/// What the gossip of a message dated `at` teaches of its recipients' keys:
/// a key replaces one gossiped by older mail.
pub(super) fn learn_gossip(message: &MessageRef, at: i64, gossip: &[Gossip]) -> Vec<Statement> {
    gossip
        .iter()
        .map(|Gossip { address, armored }| {
            statement!(
                format!(
                    "INSERT INTO autocrypt_peers (email, last_seen, autocrypt_timestamp, gossip_timestamp, gossip_key)
                     SELECT ?1, 0, 0, ?2, ?5
                     WHERE {LEARNABLE}
                     ON CONFLICT (email) DO UPDATE SET
                       gossip_timestamp = excluded.gossip_timestamp,
                       gossip_key = excluded.gossip_key
                     WHERE excluded.gossip_timestamp >= gossip_timestamp"
                ),
                address.as_str(),
                at,
                message.account.as_str(),
                message.mailbox.as_str(),
                armored.as_str()
            )
        })
        .collect()
}

impl MailStore {
    async fn autocrypt_peer(&self, email: &str) -> Result<Option<Peer>, CoreError> {
        let rows = self
            .rows(statement!(
                "SELECT last_seen, autocrypt_timestamp, COALESCE(public_key, gossip_key),
                   public_key IS NULL, prefer_encrypt
                 FROM autocrypt_peers WHERE email = ? AND COALESCE(public_key, gossip_key) IS NOT NULL",
                email
            ))
            .await?;
        rows.first()
            .map(|row| {
                Ok(Peer {
                    last_seen: integer(row, 0)?,
                    autocrypt_timestamp: integer(row, 1)?,
                    public_key: text(row, 2)?.to_owned(),
                    gossiped: integer(row, 3)? == 1,
                    prefer: if integer(row, 4)? == 1 {
                        PreferEncrypt::Mutual
                    } else {
                        PreferEncrypt::NoPreference
                    },
                })
            })
            .transpose()
    }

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
