//! Mail core shared by the app on every platform, exported through `UniFFI`;
//! the generated bindings are the contract. On web it is a WebAssembly
//! module, so await `uniffiInitAsync` before the first call. Every call is
//! async except `build_message` and `configure_relay`.

#![allow(
    clippy::missing_errors_doc,
    reason = "every call fails with CoreError, described on the enum"
)]
#![cfg_attr(
    test,
    allow(
        clippy::must_use_candidate,
        reason = "the parsers are re-exported for the property tests only"
    )
)]

mod autocrypt;
mod body;
mod carddav;
mod category;
mod compose;
mod dav;
mod discover;
mod error;
mod imap;
mod kdf;
#[cfg(test)]
mod parsers;
mod pgp;
mod probe;
#[cfg(test)]
mod properties;
mod providers;
mod sanitize;
mod session;
mod smime;
mod smtp;
mod store;
mod summary;
mod text;
mod tls;
mod trackers;
mod transport;
mod types;
mod unsubscribe;
mod utf7;
mod vcard;

pub use category::Category;
pub use error::{CoreError, TlsFailure};
pub use kdf::password_key;
pub use session::MailSession;
pub use store::{MailStore, OlderMail, SqlRunner};
pub use transport::{AddrFilter, is_public};
pub use types::*;

use imap::ImapConn;
use smtp::SmtpConn;

#[cfg(target_arch = "wasm32")]
extern crate uniffi_runtime_wasm as _;

uniffi::setup_scaffolding!();

/// The text part of a formatted message, built from its HTML.
#[uniffi::export]
#[must_use]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI hands strings over by value"
)]
pub fn html_to_text(html: String) -> String {
    text::html_to_text(&html)
}

/// A mailbox name as people read it, from the way IMAP writes it.
#[uniffi::export]
#[must_use]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI hands strings over by value"
)]
pub fn mailbox_display_name(name: String) -> String {
    utf7::decode(&name)
}

/// The way IMAP writes a mailbox name people typed.
#[uniffi::export]
#[must_use]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI hands strings over by value"
)]
pub fn mailbox_imap_name(name: String) -> String {
    utf7::encode(&name)
}

/// A new OpenPGP key for the address, with `name` in its user ID when there is one.
#[uniffi::export]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI hands strings over by value"
)]
pub fn pgp_generate_key(name: String, email: String) -> Result<Key, CoreError> {
    let name = name.trim();
    if name.is_empty() {
        pgp::generate(&format!("<{email}>"))
    } else {
        pgp::generate(&format!("{name} <{email}>"))
    }
}

/// The OpenPGP secret key with an ML-KEM subkey added; as it was when it has one.
#[uniffi::export]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI hands strings over by value"
)]
pub fn pgp_add_post_quantum_subkey(armored: String) -> Result<Key, CoreError> {
    pgp::add_post_quantum(&armored)
}

/// The secret keys in an exported file, freed of their passphrase: OpenPGP,
/// armored or binary, or an S/MIME key with its certificates, in PKCS #12 or
/// PEM. `Auth` when one is protected and `passphrase` doesn't open it.
#[uniffi::export]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI hands records over by value"
)]
pub fn import_secret_keys(data: Vec<u8>, passphrase: String) -> Result<Vec<Key>, CoreError> {
    if smime::recognizes(&data) {
        smime::import_secret(&data, &passphrase)
    } else {
        pgp::import_secret(&data, &passphrase)
    }
}

/// The public keys in a file or an attachment: OpenPGP keys, armored or
/// binary, where a secret key gives its public half, or S/MIME certificates.
#[uniffi::export]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI hands records over by value"
)]
pub fn read_public_keys(data: Vec<u8>) -> Result<Vec<Key>, CoreError> {
    if smime::recognizes(&data) {
        smime::read_certificates(&data)
    } else {
        pgp::read_public(&data)
    }
}

/// The provider whose OAuth sign-in a server takes in place of a password.
#[uniffi::export]
#[must_use]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI hands strings over by value"
)]
pub fn oauth_provider(imap_host: String) -> Option<OAuthProvider> {
    providers::oauth(&imap_host)
}

/// Sets the gateway (`http://` or `https://`) whose `/relay` the web build
/// tunnels connections through; `Invalid` for another scheme. Native builds
/// connect directly and ignore it. The token goes in the WebSocket
/// subprotocol, not the URL.
#[uniffi::export]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI hands strings over by value"
)]
pub fn configure_relay(url: String, token: String) -> Result<(), CoreError> {
    transport::configure_relay(&url, token)
}

/// Autoconfig, ISPDB, known hosts, SRV, the MX host, then common host names;
/// `None` when nothing turns up. The MX host's registrable domain is also
/// looked up in known hosts and the ISPDB, to find the provider behind a
/// custom domain. The last step probes `imap.`, `smtp.`, `mail.`, the bare
/// domain and the MX host at once (993 then 143; 465 then 587 for SMTP) and
/// takes the first that greets over TLS or STARTTLS. No credentials are sent.
/// DNS goes over HTTPS to Cloudflare.
#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
pub async fn discover(email: String) -> Result<Option<DiscoveredSettings>, CoreError> {
    discover::discover(&email).await
}

/// Logs in to IMAP, then disconnects.
#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
pub async fn verify_incoming(config: AccountConfig) -> Result<(), CoreError> {
    ImapConn::open(&config.imap, &config.credentials, None)
        .await?
        .logout()
        .await
}

/// Logs in to SMTP, then disconnects.
#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
pub async fn verify_outgoing(config: AccountConfig) -> Result<(), CoreError> {
    SmtpConn::open(&config.smtp, &config.credentials)
        .await?
        .quit()
        .await
}

/// Submits the draft and returns the raw message, for appending to Sent.
/// `keyring` holds the sender's keys and the recipients' when it is encrypted.
#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
pub async fn send_message(
    config: AccountConfig,
    draft: Draft,
    keyring: Keyring,
) -> Result<Vec<u8>, CoreError> {
    let outgoing = compose::outgoing(&draft, &keyring)?;
    if outgoing.deliveries.iter().all(|d| d.recipients.is_empty()) {
        return Err(CoreError::invalid("the draft has no recipients"));
    }

    let mut smtp = SmtpConn::open(&config.smtp, &config.credentials).await?;
    for (index, delivery) in outgoing.deliveries.iter().enumerate() {
        let recipients: Vec<&str> = delivery.recipients.iter().map(String::as_str).collect();
        if let Err(err) = smtp
            .send(&draft.from.email, &recipients, delivery.raw.clone())
            .await
        {
            if index == 0 {
                return Err(err);
            }
            // An earlier copy went out: sending again would deliver it twice.
            let left: Vec<&str> = outgoing
                .deliveries
                .iter()
                .skip(index)
                .flat_map(|d| d.recipients.iter().map(String::as_str))
                .collect();
            return Err(CoreError::Unconfirmed {
                message: format!("not sent to {}: {err}", left.join(", ")),
            });
        }
    }
    // The server took the message when it answered the final dot; a failed QUIT changes nothing about that, and
    // reporting it would send the message again.
    let _ = smtp.quit().await;
    Ok(outgoing.sent)
}

/// Sends the account an Autocrypt Setup Message carrying the OpenPGP key it
/// announces, for another device to import, and returns the Setup Code
/// that opens it: shown once, never kept.
#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
pub async fn send_setup_message(
    config: AccountConfig,
    keyring: Keyring,
    prefer: PreferEncrypt,
) -> Result<String, CoreError> {
    let (code, raw) = autocrypt::setup_message(&keyring, &config.email, prefer)?;
    let mut smtp = SmtpConn::open(&config.smtp, &config.credentials).await?;
    smtp.send(&config.email, &[config.email.as_str()], raw)
        .await?;
    // As with `send_message`, the server took it at the final dot.
    let _ = smtp.quit().await;
    Ok(code)
}

/// The keys an Autocrypt Setup Message `address` sent itself carries, and
/// the preference it gives. `Auth` when `code` doesn't open it.
#[uniffi::export]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI hands records over by value"
)]
pub fn import_setup_message(
    raw: Vec<u8>,
    address: String,
    code: String,
) -> Result<SetupImport, CoreError> {
    autocrypt::import_setup_message(&raw, &address, &code)
}

/// Builds the raw message without sending it, for saving drafts; an
/// encrypted one is encrypted to `keyring`'s secret keys only. `send_at`
/// (Unix seconds) marks a draft any device sends once it is due.
#[uniffi::export]
#[expect(
    clippy::needless_pass_by_value,
    reason = "UniFFI hands records over by value"
)]
pub fn build_message(
    draft: Draft,
    keyring: Keyring,
    send_at: Option<i64>,
) -> Result<Vec<u8>, CoreError> {
    compose::build(&draft, &keyring, send_at)
}

/// Address book home URL, or `None` when the account has no contact service.
/// Discovers the server from the account's domains or the supplied `carddav_url`,
/// then looks up the address-book home set.
#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
pub async fn discover_contacts(config: AccountConfig) -> Result<Option<String>, CoreError> {
    carddav::discover(&config).await
}

#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
pub async fn list_address_books(
    config: AccountConfig,
    home: String,
) -> Result<Vec<AddressBook>, CoreError> {
    carddav::list(&config, &home).await
}

/// sync-collection when the address book supports it, else the ctag and an
/// etag listing diffed against `known`.
#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
pub async fn sync_contacts(
    config: AccountConfig,
    address_book: String,
    since: Option<ContactSyncState>,
    known: Vec<ContactTag>,
) -> Result<ContactSyncResult, CoreError> {
    carddav::sync(&config, &address_book, since, &known).await
}

/// Writes a vCard 3.0 with a new UID, as `<uid>.vcf`.
#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
pub async fn create_contact(
    config: AccountConfig,
    address_book: String,
    draft: ContactDraft,
) -> Result<Contact, CoreError> {
    carddav::create(&config, &address_book, &draft).await
}

/// Rewrites the name, emails, phones and organization of `contact.vcard`;
/// everything else on the card, its version included, is kept.
#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
pub async fn update_contact(
    config: AccountConfig,
    contact: Contact,
    draft: ContactDraft,
) -> Result<Contact, CoreError> {
    carddav::update(&config, &contact, &draft).await
}

#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
pub async fn delete_contact(
    config: AccountConfig,
    href: String,
    etag: Option<String>,
) -> Result<(), CoreError> {
    carddav::delete(&config, &href, etag.as_deref()).await
}

/// Posts `List-Unsubscribe=One-Click` to the list's https URL (RFC 8058).
/// A 2xx or 3xx answer counts as done; redirects are not followed.
#[cfg_attr(not(target_arch = "wasm32"), uniffi::export(async_runtime = "tokio"))]
#[cfg_attr(target_arch = "wasm32", uniffi::export)]
pub async fn unsubscribe_one_click(url: String) -> Result<(), CoreError> {
    unsubscribe::one_click(&url).await
}
