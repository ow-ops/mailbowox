#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Security {
    Tls,
    StartTls,
    /// Only for the local test server.
    Plain,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
    pub security: Security,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum AuthMethod {
    Password,
    /// `password` holds an OAuth 2.0 access token, sent with SASL XOAUTH2,
    /// which Gmail and Outlook take on both IMAP and SMTP.
    Xoauth2,
}

#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct Credentials {
    pub username: String,
    pub password: String,
    pub method: AuthMethod,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("username", &self.username)
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

/// `CardDAV` calls reuse `credentials`. Address-book URLs are absolute.
/// Plain `http` is accepted only when `carddav_url` is `http`
/// and the IMAP security is `Plain` (the local test server).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AccountConfig {
    pub email: String,
    pub display_name: String,
    pub imap: ServerConfig,
    pub smtp: ServerConfig,
    pub credentials: Credentials,
    /// Where contact discovery starts instead of the email domain's records.
    pub carddav_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum, serde::Serialize, serde::Deserialize)]
pub enum MailboxRole {
    Inbox,
    Sent,
    Drafts,
    Trash,
    Junk,
    Archive,
    All,
    Flagged,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct Mailbox {
    pub name: String,
    pub delimiter: Option<String>,
    pub role: Option<MailboxRole>,
    pub selectable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct Address {
    pub name: Option<String>,
    pub email: String,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize,
)]
#[expect(clippy::struct_excessive_bools, reason = "IMAP's system flags")]
pub struct Flags {
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub draft: bool,
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct MessageSummary {
    pub uid: u32,
    pub flags: Flags,
    pub subject: String,
    pub from: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    /// Where the sender asks for replies, when not to `from`.
    pub reply_to: Vec<Address>,
    /// The addresses the receiving server recorded the message as delivered to.
    pub delivered_to: Vec<String>,
    /// Unix seconds.
    pub date: i64,
    /// Message ids carry no angle brackets, here and in `in_reply_to` and
    /// `references`.
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// The first ~200 characters of the text.
    pub preview: String,
    pub has_attachments: bool,
    pub size: u32,
    /// From the headers; the store puts people you write to and senders you
    /// moved in a category of their own before it.
    #[serde(default)]
    pub category: crate::category::Category,
    /// Unix seconds: a draft saved to be sent later, and when.
    #[serde(default)]
    pub send_at: Option<i64>,
    /// What the message says of its sender's Autocrypt key, when synced.
    #[serde(skip)]
    pub autocrypt: AutocryptSeen,
}

/// A synced message's `Autocrypt` header (Autocrypt Level 1). `at` is the
/// message's date, or the time it arrived when that is earlier.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Enum)]
pub enum AutocryptSeen {
    /// Nothing to learn from: a report, several senders, or not synced.
    #[default]
    Ignored,
    Absent {
        at: i64,
    },
    Key {
        at: i64,
        /// Armored: the key the header carries.
        armored: String,
        prefer: PreferEncrypt,
    },
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum, serde::Serialize, serde::Deserialize,
)]
pub enum PreferEncrypt {
    #[default]
    NoPreference,
    /// Encrypt whenever both ends can.
    Mutual,
}

/// An Autocrypt Setup Message the account sent itself.
#[derive(uniffi::Record)]
pub struct SetupMessage {
    pub raw: Vec<u8>,
    /// The Setup Code is 36 digits in nine blocks, the ones this app makes;
    /// else it is any text.
    pub numeric: bool,
    /// The first digits of the Setup Code, as the message gives them.
    pub begin: Option<String>,
}

/// What an Autocrypt Setup Message carried.
#[derive(uniffi::Record)]
pub struct SetupImport {
    pub keys: Vec<Key>,
    pub prefer: PreferEncrypt,
}

/// A recipient's key, armored, as another recipient's mail gave it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Gossip {
    pub address: String,
    pub armored: String,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize,
)]
pub struct SyncState {
    pub uid_validity: u32,
    pub uid_next: u32,
    pub highest_modseq: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MailboxUids {
    pub uid_validity: u32,
    pub uids: Vec<u32>,
}

/// A message the caller has cached, for `sync` to compare with the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct KnownMessage {
    pub uid: u32,
    pub flags: Flags,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncResult {
    pub state: SyncState,
    /// The cached copy of the mailbox is stale (the UID validity changed or
    /// there was no prior state): drop it and start over from `changed`.
    pub reset: bool,
    /// New or flag-changed messages, newest first; at most `limit` new ones.
    pub changed: Vec<MessageSummary>,
    /// The `known` UIDs that are gone from the server.
    pub vanished: Vec<u32>,
    /// More than `limit` messages are new: those older than the new ones in
    /// `changed` were left out, so the cache has a gap below them.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct AttachmentInfo {
    /// The part's position in the parsed message, for `fetch_attachment`.
    pub index: u32,
    pub filename: Option<String>,
    pub mime_type: String,
    pub size: u32,
    pub content_id: Option<String>,
    /// Shown in the HTML body, so not offered as an attachment.
    pub inline: bool,
    /// Where the part is in the message as IMAP numbers it ("2", "1.3"),
    /// for fetching it alone. `None` for a part that has no such number of
    /// its own: the only part of a message, or one inside an attached message.
    pub section: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct MessageBody {
    pub uid: u32,
    /// Sanitised: no scripts, forms, event handlers or `<style>` blocks, and
    /// remote resources removed unless `allow_remote`. Images the message
    /// carries and names by `cid:` are inlined as `data:` URLs.
    pub html: Option<String>,
    pub text: Option<String>,
    pub has_remote_content: bool,
    /// Remote loads removed from `html` (images, backgrounds, style URLs); 0
    /// with `allow_remote`.
    pub blocked_remote: u32,
    /// Who the tracking pixels removed from `html` reported to: a known
    /// service's name, else the domain. Removed with `allow_remote` too, and
    /// not counted in `blocked_remote`.
    #[serde(default)]
    pub trackers: Vec<String>,
    pub attachments: Vec<AttachmentInfo>,
    /// The `mailto:` and `https:` URLs of `List-Unsubscribe`, in its order.
    pub list_unsubscribe: Vec<String>,
    /// `List-Unsubscribe-Post` asks for one-click unsubscription (RFC 8058):
    /// a POST to the https URL, with `unsubscribe_one_click`.
    pub list_unsubscribe_one_click: bool,
    /// Only the message as a whole counts: an encrypted part inside a plain
    /// message leaves it `None`, as its other parts were readable by anyone.
    #[serde(default)]
    pub encryption: Encryption,
    #[serde(default)]
    pub signature: Option<SignatureCheck>,
    /// What the encrypted payload's `Autocrypt-Gossip` headers give of the
    /// recipients' keys: learned when the body is fetched, not kept with it.
    #[serde(skip)]
    pub gossip: Vec<Gossip>,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum, serde::Serialize, serde::Deserialize,
)]
pub enum Encryption {
    #[default]
    None,
    Decrypted,
    /// None of the keys given opens it: `text`, `html` and `attachments` are empty.
    Undecryptable,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct SignatureCheck {
    pub status: SignatureStatus,
    /// The signing key's, or the S/MIME signer's certificate's (SHA-256), in
    /// upper-case hex, when it is known.
    pub fingerprint: Option<String>,
    /// The S/MIME signer's certificate, in PEM, as the message carried it.
    #[serde(default)]
    pub certificate: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum, serde::Serialize, serde::Deserialize)]
pub enum SignatureStatus {
    /// Made by a key that belongs to the sender's address, over this content;
    /// for S/MIME, by a trusted certificate.
    Valid,
    /// The content changed since it was signed, or the signature is broken.
    Invalid,
    /// None of the keys given made it, or the message doesn't carry the
    /// certificate that did.
    UnknownKey,
    /// A good signature by a key or a certificate that doesn't name the
    /// sender's address.
    OtherSigner,
    /// A good S/MIME signature by a certificate no authority for mail vouches
    /// for and the user hasn't accepted.
    Untrusted,
}

/// Keys handed to the core for one call, as `Key::armored` holds them. No
/// `Debug`: it holds secret keys.
#[derive(Clone, Default, uniffi::Record)]
pub struct Keyring {
    /// The account's own: they open what was encrypted to it.
    pub secret: Vec<String>,
    /// Others', to check signatures with. An S/MIME certificate here is
    /// trusted as it is.
    pub public: Vec<String>,
}

/// What encrypting to some addresses would take, for the composer to show
/// and for sending.
#[derive(uniffi::Record)]
pub struct EncryptionPlan {
    /// The keys and certificates to encrypt with.
    pub keyring: Keyring,
    /// The addresses `keyring` reaches none of: empty when OpenPGP or S/MIME
    /// covers them all. `None` when the account has no key of its own.
    pub lacking: Option<Vec<String>>,
    pub recommendation: Recommendation,
}

/// Autocrypt Level 1's recommendation, for every recipient together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Recommendation {
    /// A recipient can't be encrypted to.
    Disable,
    /// Possible, but a recipient may no longer read it: their key is old or
    /// was only passed on by others.
    Discourage,
    Available,
    /// Every recipient and the sender asked for it, or the message answers
    /// encrypted mail.
    Encrypt,
}

/// An OpenPGP key, or an S/MIME certificate, as stored. `armored` holds the
/// secret parts when it has them, so no `Debug`: OpenPGP armor, or PEM with
/// the private key and the certificates.
#[derive(Clone, uniffi::Record)]
pub struct Key {
    pub armored: String,
    /// Upper-case hex: the certificate's SHA-256 for S/MIME.
    pub fingerprint: String,
    /// The addresses its user IDs or its certificate name, lower-cased.
    pub emails: Vec<String>,
    /// For S/MIME, the certificate's common name.
    pub user_ids: Vec<String>,
    /// Seconds since the epoch: when the certificate starts to be valid for S/MIME.
    pub created_at: i64,
    /// OpenPGP: it has an ML-KEM subkey to encrypt to.
    pub post_quantum: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OutgoingAttachment {
    pub filename: String,
    pub mime_type: String,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct Draft {
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    /// Signed, and encrypted to every recipient and to the sender. Messages
    /// queued before it existed weren't.
    #[serde(default)]
    pub encrypt: bool,
    /// Announces the sender's OpenPGP key in an `Autocrypt` header, with this
    /// preference. Messages queued before it existed don't.
    #[serde(default)]
    pub autocrypt: Option<PreferEncrypt>,
    /// Kept in rows of their own by the outbox.
    #[serde(skip)]
    pub attachments: Vec<OutgoingAttachment>,
}

/// How a device's claim on a draft to send later went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Claim {
    /// This device alone has it.
    Held,
    /// Another device has it, or is removing it.
    Taken,
    /// No longer in the mailbox.
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OAuthProvider {
    Microsoft,
    Google,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DiscoveredSettings {
    /// `imap` and `smtp` are both set, except when a probe reached only one.
    pub imap: Option<ServerConfig>,
    pub smtp: Option<ServerConfig>,
    pub username: String,
    /// `autoconfig`, `ispdb`, `provider`, `srv`, `mx` or `probe`.
    pub source: String,
    /// `carddav_url` comes from the known hosts only.
    pub carddav_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AddressBook {
    pub href: String,
    pub name: String,
    pub ctag: Option<String>,
    pub sync_token: Option<String>,
    pub read_only: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct ContactSyncState {
    pub sync_token: Option<String>,
    pub ctag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContactTag {
    pub href: String,
    pub etag: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct ContactValue {
    pub value: String,
    /// The first TYPE parameter, lowercased, such as work, home or cell; `pref`
    /// and `internet` are skipped.
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Contact {
    /// Empty when the card has no UID.
    pub uid: String,
    pub href: String,
    pub etag: Option<String>,
    /// The card's FN, else its first email address, else empty.
    pub name: String,
    pub given: Option<String>,
    pub family: Option<String>,
    pub emails: Vec<ContactValue>,
    pub phones: Vec<ContactValue>,
    /// The first component of ORG.
    pub organization: Option<String>,
    /// A URI as the card has it, or a data: URI for an inline photo.
    pub photo: Option<String>,
    /// The whole card, for update.
    pub vcard: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContactSyncResult {
    pub state: ContactSyncState,
    /// The cached contacts of the address book are stale: drop them and start
    /// over from `changed`.
    pub reset: bool,
    pub changed: Vec<Contact>,
    /// Hrefs of the deleted contacts.
    pub removed: Vec<String>,
    /// Hrefs the server listed but could not serve; their cached cards stay.
    pub kept: Vec<String>,
}

/// The fields an update rewrites; the card's other properties, its photo
/// included, stay as they are.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContactDraft {
    pub name: String,
    pub given: Option<String>,
    pub family: Option<String>,
    pub emails: Vec<ContactValue>,
    pub phones: Vec<ContactValue>,
    pub organization: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MailItem {
    pub account: String,
    pub mailbox: String,
    pub uid_validity: u32,
    pub summary: MessageSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StoredMessage {
    pub account: String,
    pub mailbox: String,
    pub uid_validity: u32,
    pub uid: u32,
    pub thread: String,
    pub summary: MessageSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MessageRef {
    pub account: String,
    pub mailbox: String,
    pub uid_validity: u32,
    pub uid: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct Oldest {
    pub uid: u32,
    pub date: i64,
    pub uid_validity: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncOutcome {
    pub reset: bool,
    pub truncated: bool,
    /// Unread messages new since the last sync; empty on the first sync and on a reset.
    pub arrived: Vec<MessageSummary>,
    pub uid_validity: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MailboxRef {
    pub account: String,
    pub mailbox: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PageCursor {
    pub date: i64,
    pub account: String,
    pub uid: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
#[expect(clippy::struct_excessive_bools, reason = "each filter is on or off")]
pub struct ListFilter {
    pub unread: bool,
    pub flagged: bool,
    pub attachments: bool,
    /// Mail with one of `me` in To.
    pub to_me: bool,
    /// Mail with one of `me` in Cc.
    pub cc_me: bool,
    pub me: Vec<String>,
    /// Mail dated from this Unix second on.
    pub since: Option<i64>,
    pub category: Option<crate::category::Category>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Conversation {
    /// The newest message in the viewed mailbox.
    pub latest: StoredMessage,
    /// The whole conversation across the account's mailboxes, oldest first, one copy per message.
    pub messages: Vec<StoredMessage>,
    /// Its messages in the viewed mailbox, oldest first.
    pub in_view: Vec<StoredMessage>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct SearchQuery {
    /// Normalized words, each of which must appear.
    pub terms: Vec<String>,
    /// Some terms belong to one field (`from:`, `subject:`), which the app checks.
    pub fields: bool,
    pub seen: Option<bool>,
    pub flagged: bool,
    pub attachments: bool,
}

/// A message waiting in the outbox; its draft comes without the attachments.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QueuedMessage {
    pub id: i64,
    pub account: String,
    /// Unix seconds.
    pub queued_at: i64,
    pub error: Option<String>,
    pub draft: Draft,
    /// The draft this device claimed to send later, still in its mailbox.
    pub claim: Option<DraftRef>,
}

/// A draft in one of the account's mailboxes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record, serde::Serialize, serde::Deserialize)]
pub struct DraftRef {
    pub mailbox: String,
    pub uid_validity: u32,
    pub uid: u32,
}

/// A draft saved to be sent later; `send_at` in Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScheduledDraft {
    pub draft: DraftRef,
    pub send_at: i64,
}

/// An attachment of a composer's local draft. One that was still downloading
/// when the draft was kept has no data, and is fetched again when it reopens.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DraftAttachment {
    pub key: String,
    pub filename: String,
    pub mime_type: String,
    pub size: u64,
    pub data: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StoredAddressBook {
    pub account: String,
    pub book: AddressBook,
}

/// A row of the contact list: the first address stands for the contact.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContactRow {
    pub account: String,
    pub href: String,
    pub name: String,
    pub organization: Option<String>,
    pub email: Option<String>,
    /// What the list sorts by, family name first; its first letter heads a section.
    pub sort: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContactAddress {
    pub name: String,
    pub email: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StoredContact {
    pub account: String,
    pub book: String,
    pub contact: Contact,
}

/// Where an address's picture was found, `None` when nowhere.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Avatar {
    pub source: Option<String>,
    /// Unix seconds.
    pub checked_at: i64,
}
