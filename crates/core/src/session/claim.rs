//! Claiming a draft saved to be sent later, so that one device alone sends
//! it. A device claims with a keyword of its own and holds the draft while
//! that keyword is the only claim on it: of two devices claiming at once, the
//! second sees the first's keyword, so both can't hold it, at worst neither.

use io_imap::{
    rfc3501::fetch::{ImapMessageFetch, ImapMessageFetchOptions},
    rfc4315::expunge_uid::ImapMessageExpungeUid,
    types::{
        core::Atom,
        fetch::MessageDataItem,
        flag::{Flag, FlagFetch, FlagPerm, StoreType},
        sequence::SequenceSet,
    },
};

use super::{MailSession, condstore_parameters, open, require_uid_expunge, store};
use crate::{
    body,
    error::CoreError,
    imap::{ImapConn, uid_set},
    summary::uid_flags_items,
    types::{Claim, Draft, Keyring},
};

/// Every claim keyword starts so; the rest is the device's own.
const CLAIM: &str = "$mbxsend-";

/// What a draft's flags say of the devices after it.
struct Marks {
    deleted: bool,
    claims: Vec<String>,
}

impl Marks {
    fn only(&self, keyword: &str) -> bool {
        self.claims == [keyword]
    }
}

#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
impl MailSession {
    /// Whether drafts in `mailbox` can be claimed: the server must keep new
    /// keywords and expunge one message alone.
    pub async fn can_schedule(&self, mailbox: String) -> Result<bool, CoreError> {
        let mut guard = self.inner.lock().await;
        let conn = &mut open(&mut guard)?.conn;
        if require_uid_expunge(conn).is_err() {
            return Ok(false);
        }
        let parameters = condstore_parameters(conn);
        let selected = conn.select(&mailbox, parameters).await?;
        Ok(selected
            .permanent_flags
            .is_some_and(|flags| flags.contains(&FlagPerm::Asterisk)))
    }

    /// Claims the draft for the device whose keyword is `keyword`. Another
    /// device's claim makes it `Taken`, unless `take_over` removes it first:
    /// for the user sending it themselves.
    pub async fn claim_draft(
        &self,
        mailbox: String,
        uid_validity: u32,
        uid: u32,
        keyword: String,
        take_over: bool,
    ) -> Result<Claim, CoreError> {
        let own = claim_flag(&keyword)?;
        let mut guard = self.inner.lock().await;
        let conn = &mut open(&mut guard)?.conn;
        conn.ensure_selected(&mailbox, uid_validity).await?;
        let set = one(uid)?;
        let Some(marks) = read_marks(conn, &set).await? else {
            return Ok(Claim::Gone);
        };
        if marks.deleted {
            return Ok(Claim::Taken);
        }
        let others = marks
            .claims
            .iter()
            .filter(|claim| **claim != keyword)
            .map(|claim| claim_flag(claim))
            .collect::<Result<Vec<_>, _>>()?;
        if !others.is_empty() {
            if !take_over {
                return Ok(Claim::Taken);
            }
            store(conn, set.clone(), StoreType::Remove, others).await?;
        }
        store(conn, set.clone(), StoreType::Add, vec![own.clone()]).await?;
        let Some(marks) = read_marks(conn, &set).await? else {
            return Ok(Claim::Gone);
        };
        if !marks.deleted && marks.only(&keyword) {
            return Ok(Claim::Held);
        }
        store(conn, set, StoreType::Remove, vec![own]).await?;
        Ok(Claim::Taken)
    }

    /// Removes the draft if `keyword` still holds it, before it goes out:
    /// `Held` once removed. A device that took it over meanwhile makes it
    /// `Taken`, and the draft stays for that device.
    pub async fn take_draft(
        &self,
        mailbox: String,
        uid_validity: u32,
        uid: u32,
        keyword: String,
    ) -> Result<Claim, CoreError> {
        let own = claim_flag(&keyword)?;
        let mut guard = self.inner.lock().await;
        let conn = &mut open(&mut guard)?.conn;
        conn.ensure_selected(&mailbox, uid_validity).await?;
        require_uid_expunge(conn)?;
        let set = one(uid)?;
        let Some(marks) = read_marks(conn, &set).await? else {
            return Ok(Claim::Gone);
        };
        if !marks.only(&keyword) {
            store(conn, set, StoreType::Remove, vec![own]).await?;
            return Ok(Claim::Taken);
        }
        store(conn, set.clone(), StoreType::Add, vec![Flag::Deleted]).await?;
        // A take-over between the two reads finds it deleted and steps back.
        let Some(marks) = read_marks(conn, &set).await? else {
            return Ok(Claim::Gone);
        };
        if !marks.only(&keyword) {
            store(conn, set, StoreType::Remove, vec![Flag::Deleted, own]).await?;
            return Ok(Claim::Taken);
        }
        conn.exec(ImapMessageExpungeUid::new(set.clone())).await?;
        // A device stepping back may have cleared `\Deleted` just before the expunge: then the draft stays, and
        // is not this device's to send yet.
        Ok(match read_marks(conn, &set).await? {
            None => Claim::Held,
            Some(_) => Claim::Taken,
        })
    }

    /// The draft as `build_message` was given it; an encrypted one opens with
    /// `keyring`, the account's keys.
    pub async fn open_draft(
        &self,
        mailbox: String,
        uid_validity: u32,
        uid: u32,
        keyring: Keyring,
    ) -> Result<Draft, CoreError> {
        let raw = self.fetch_raw(&mailbox, uid_validity, uid, true).await?;
        body::draft(&raw, &keyring)
    }

    /// Gives up `keyword`'s claim, leaving the draft for later or for others.
    pub async fn release_draft(
        &self,
        mailbox: String,
        uid_validity: u32,
        uid: u32,
        keyword: String,
    ) -> Result<(), CoreError> {
        let own = claim_flag(&keyword)?;
        let mut guard = self.inner.lock().await;
        let conn = &mut open(&mut guard)?.conn;
        conn.ensure_selected(&mailbox, uid_validity).await?;
        store(conn, one(uid)?, StoreType::Remove, vec![own]).await
    }
}

/// Claim keywords are lowercase, as servers may lowercase keywords.
fn claim_flag(keyword: &str) -> Result<Flag<'static>, CoreError> {
    let valid = keyword.strip_prefix(CLAIM).is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    });
    if !valid {
        return Err(CoreError::invalid(format!("{keyword} is no claim keyword")));
    }
    Atom::try_from(keyword.to_owned())
        .map(Flag::Keyword)
        .map_err(CoreError::invalid)
}

fn one(uid: u32) -> Result<SequenceSet, CoreError> {
    uid_set(&[uid]).ok_or_else(|| CoreError::invalid("UID 0 names no message"))
}

async fn read_marks(conn: &mut ImapConn, set: &SequenceSet) -> Result<Option<Marks>, CoreError> {
    let opts = ImapMessageFetchOptions {
        uid: true,
        ..Default::default()
    };
    let fetched = conn
        .exec(ImapMessageFetch::new(set.clone(), uid_flags_items(), opts))
        .await?;
    Ok(fetched.data.values().find_map(|items| {
        items.as_ref().iter().find_map(|item| match item {
            MessageDataItem::Flags(flags) => Some(marks_of(flags)),
            _ => None,
        })
    }))
}

fn marks_of(flags: &[FlagFetch<'_>]) -> Marks {
    let mut marks = Marks {
        deleted: false,
        claims: Vec::new(),
    };
    for flag in flags {
        match flag {
            FlagFetch::Flag(Flag::Deleted) => marks.deleted = true,
            FlagFetch::Flag(Flag::Keyword(atom)) => {
                let keyword = atom.as_ref().to_ascii_lowercase();
                if keyword.starts_with(CLAIM) {
                    marks.claims.push(keyword);
                }
            }
            _ => {}
        }
    }
    marks
}
