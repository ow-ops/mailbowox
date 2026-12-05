//! Message summaries built from one FETCH: flags, size, structure, a few
//! header fields and the first bytes of the body, never the whole message.

use std::num::NonZeroU32;

use io_imap::types::{
    body::{BodyStructure, SpecificFields},
    core::{AString, NString, Vec1},
    fetch::{MacroOrMessageDataItemNames, MessageDataItem, MessageDataItemName, Section},
    flag::{Flag, FlagFetch},
};
use mail_parser::{AddressList, DateTime, HeaderName, MessageParser, MessageRef};

use crate::{
    autocrypt, category, compose,
    types::{Address, AutocryptSeen, Flags, MessageSummary},
};

const PREVIEW_CHARS: usize = 200;
const PREVIEW_BYTES: u32 = 2048;
const HEADER_FIELDS: [&str; 14] = [
    "DATE",
    "SUBJECT",
    "FROM",
    "TO",
    "CC",
    "REPLY-TO",
    "DELIVERED-TO",
    "MESSAGE-ID",
    "IN-REPLY-TO",
    "REFERENCES",
    "CONTENT-TYPE",
    "CONTENT-TRANSFER-ENCODING",
    "AUTOCRYPT",
    compose::SEND_AT,
];

#[expect(
    clippy::expect_used,
    reason = "the header names are atoms and the preview length is non-zero"
)]
pub(crate) fn summary_items() -> MacroOrMessageDataItemNames<'static> {
    let fields = HEADER_FIELDS
        .iter()
        .chain(&category::HEADERS)
        .map(|&field| AString::try_from(field).expect("header names are atoms"))
        .collect::<Vec<_>>();
    let fields = Vec1::try_from(fields).expect("the field list is not empty");

    MacroOrMessageDataItemNames::MessageDataItemNames(vec![
        MessageDataItemName::Uid,
        MessageDataItemName::Flags,
        MessageDataItemName::Rfc822Size,
        MessageDataItemName::InternalDate,
        MessageDataItemName::BodyStructure,
        MessageDataItemName::BodyExt {
            section: Some(Section::HeaderFields(None, fields)),
            partial: None,
            peek: true,
        },
        MessageDataItemName::BodyExt {
            section: Some(Section::Text(None)),
            partial: Some((0, NonZeroU32::new(PREVIEW_BYTES).expect("non-zero"))),
            peek: true,
        },
    ])
}

/// The UID and the `Autocrypt-Setup-Message` header alone.
#[expect(clippy::expect_used, reason = "the header name is an atom")]
pub(crate) fn setup_header_items() -> MacroOrMessageDataItemNames<'static> {
    MacroOrMessageDataItemNames::MessageDataItemNames(vec![
        MessageDataItemName::Uid,
        MessageDataItemName::BodyExt {
            section: Some(Section::HeaderFields(
                None,
                Vec1::from(
                    AString::try_from("AUTOCRYPT-SETUP-MESSAGE").expect("a header name is an atom"),
                ),
            )),
            partial: None,
            peek: true,
        },
    ])
}

pub(crate) fn uid_flags_items() -> MacroOrMessageDataItemNames<'static> {
    MacroOrMessageDataItemNames::MessageDataItemNames(vec![
        MessageDataItemName::Uid,
        MessageDataItemName::Flags,
    ])
}

pub(crate) fn uid_of(items: &[MessageDataItem<'_>]) -> Option<u32> {
    items.iter().find_map(|item| match item {
        MessageDataItem::Uid(uid) => Some(uid.get()),
        _ => None,
    })
}

pub(crate) fn flags_of(items: &[MessageDataItem<'_>]) -> Option<Flags> {
    items.iter().find_map(|item| match item {
        MessageDataItem::Flags(flags) => Some(Flags::from_fetch(flags)),
        _ => None,
    })
}

pub(crate) fn summary(items: &[MessageDataItem<'_>]) -> Option<MessageSummary> {
    let mut header: &[u8] = &[];
    let mut text: &[u8] = &[];
    let mut internal_date = 0;
    let mut size = 0;
    let mut has_attachments = false;

    for item in items {
        match item {
            MessageDataItem::Rfc822Size(n) => size = *n,
            MessageDataItem::InternalDate(date) => internal_date = date.as_ref().timestamp(),
            MessageDataItem::BodyStructure(body) | MessageDataItem::Body(body) => {
                has_attachments = message_has_attachments(body);
            }
            MessageDataItem::BodyExt {
                section: Some(Section::HeaderFields(..)),
                data,
                ..
            } => {
                header = bytes(data);
            }
            MessageDataItem::BodyExt {
                section: Some(Section::Text(None)),
                data,
                ..
            } => {
                text = bytes(data);
            }
            _ => {}
        }
    }

    let raw = [header, text].concat();
    let message = MessageParser::new().parse(&raw);
    let message = message.as_ref().map(mail_parser::Message::root);
    let from = addresses(message.and_then(|m| m.from()));
    let date = message
        .and_then(|m| m.date())
        .map_or(internal_date, |date| date.to_timestamp());

    Some(MessageSummary {
        uid: uid_of(items)?,
        flags: flags_of(items).unwrap_or_default(),
        subject: message
            .and_then(|m| m.subject())
            .unwrap_or_default()
            .to_owned(),
        // A date to come counts as the time it arrived.
        autocrypt: message.map_or_default(|m| {
            let at = if internal_date > 0 {
                date.min(internal_date)
            } else {
                date
            };
            autocrypt_seen(m, &from, at)
        }),
        from,
        to: addresses(message.and_then(|m| m.to())),
        cc: addresses(message.and_then(|m| m.cc())),
        reply_to: addresses(message.and_then(|m| m.reply_to())),
        delivered_to: message.map_or_default(delivered_to),
        date,
        message_id: message.and_then(|m| m.message_id()).map(str::to_owned),
        in_reply_to: message
            .and_then(|m| m.in_reply_to())
            .and_then(|ids| ids.first())
            .map(str::to_owned),
        references: message
            .and_then(|m| m.references())
            .map_or_default(|ids| ids.iter().map(str::to_owned).collect()),
        preview: message.map_or_default(preview),
        has_attachments,
        size,
        category: message.map_or_default(category::classify),
        send_at: message.and_then(send_at),
    })
}

fn send_at(message: MessageRef<'_>) -> Option<i64> {
    let value = message.headers().get(compose::SEND_AT)?.value().as_text()?;
    DateTime::parse_rfc822(value).map(|at| at.to_timestamp())
}

// Replies quote what they answer, so the quoted lines and the "On ..., Alice wrote:" line above
// them are dropped; the rest runs on one line, as the list shows it. Encrypted mail shows none
// of its ciphertext, and signed text none of its armor.
fn preview(message: MessageRef<'_>) -> String {
    let encrypted = message.content_type().is_some_and(|content_type| {
        content_type.ctype().eq_ignore_ascii_case("multipart")
            && content_type
                .subtype()
                .is_some_and(|subtype| subtype.eq_ignore_ascii_case("encrypted"))
    });
    let Some(text) = message
        .body_preview(PREVIEW_BYTES as usize)
        .filter(|_| !encrypted)
    else {
        return String::new();
    };
    let mut kept: Vec<&str> = Vec::new();
    let mut quoting = false;
    let mut armor_headers = false;
    for line in text.lines().map(str::trim) {
        if line == "-----BEGIN PGP MESSAGE-----" {
            return String::new();
        } else if line == "-----BEGIN PGP SIGNATURE-----" {
            break;
        } else if line == "-----BEGIN PGP SIGNED MESSAGE-----" {
            armor_headers = true;
        } else if armor_headers {
            armor_headers = !line.is_empty();
        } else if line.starts_with('>') {
            if !quoting && kept.last().is_some_and(|last| last.ends_with(':')) {
                kept.pop();
            }
            quoting = true;
        } else if !line.is_empty() {
            quoting = false;
            kept.push(line);
        }
    }
    kept.iter()
        .flat_map(|line| line.split_whitespace())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(PREVIEW_CHARS)
        .collect()
}

/// Reports, such as bounces, and mail from several senders teach nothing of
/// anyone's key.
fn autocrypt_seen(message: MessageRef<'_>, from: &[Address], at: i64) -> AutocryptSeen {
    let report = message.content_type().is_some_and(|content_type| {
        content_type.ctype().eq_ignore_ascii_case("multipart")
            && content_type
                .subtype()
                .is_some_and(|subtype| subtype.eq_ignore_ascii_case("report"))
    });
    let (false, [sender]) = (report, from) else {
        return AutocryptSeen::Ignored;
    };
    let values = message
        .headers()
        .all("Autocrypt")
        .filter_map(|header| header.value().as_text());
    match autocrypt::read(values, &sender.email) {
        Some((armored, prefer)) => AutocryptSeen::Key {
            at,
            armored,
            prefer,
        },
        None => AutocryptSeen::Absent { at },
    }
}

fn delivered_to(message: MessageRef<'_>) -> Vec<String> {
    message
        .headers()
        .all(HeaderName::DeliveredTo)
        .filter_map(|header| Some(header.value().as_text()?.trim().to_owned()))
        .collect()
}

pub(crate) fn addresses(list: Option<AddressList<'_>>) -> Vec<Address> {
    let Some(list) = list else {
        return Vec::new();
    };
    list.mailboxes()
        .filter_map(|mailbox| {
            Some(Address {
                name: mailbox.name().map(str::to_owned),
                email: mailbox.address()?.to_owned(),
            })
        })
        .collect()
}

fn bytes<'a>(data: &'a NString<'_>) -> &'a [u8] {
    data.0.as_ref().map_or(&[], AsRef::as_ref)
}

/// The signature and the encrypted data of a message signed or encrypted as
/// a whole are no attachments of the sender's, and what encrypted mail
/// carries can't be told from outside.
fn message_has_attachments(body: &BodyStructure<'_>) -> bool {
    match body {
        BodyStructure::Multi {
            bodies, subtype, ..
        } => {
            let subtype = subtype.as_ref();
            if subtype.eq_ignore_ascii_case(b"encrypted") {
                false
            } else if subtype.eq_ignore_ascii_case(b"signed") {
                bodies
                    .as_ref()
                    .first()
                    .is_some_and(structure_has_attachments)
            } else {
                structure_has_attachments(body)
            }
        }
        BodyStructure::Single { body: part, .. } => {
            let encrypted = matches!(
                &part.specific,
                SpecificFields::Basic { r#type, subtype }
                    if r#type.as_ref().eq_ignore_ascii_case(b"application")
                        && [b"pkcs7-mime".as_slice(), b"x-pkcs7-mime"]
                            .iter()
                            .any(|name| subtype.as_ref().eq_ignore_ascii_case(name))
            );
            !encrypted && structure_has_attachments(body)
        }
    }
}

/// A part counts as an attachment when it says so, or when it is neither
/// text nor an inline image referenced by Content-ID.
fn structure_has_attachments(body: &BodyStructure<'_>) -> bool {
    match body {
        BodyStructure::Multi { bodies, .. } => {
            bodies.as_ref().iter().any(structure_has_attachments)
        }
        BodyStructure::Single {
            body,
            extension_data,
        } => {
            let disposition = extension_data
                .as_ref()
                .and_then(|data| data.tail.as_ref())
                .and_then(|tail| tail.disposition.as_ref())
                .map(|(kind, _)| kind.as_ref().to_ascii_lowercase());
            match disposition.as_deref() {
                Some(b"attachment") => true,
                Some(b"inline") => false,
                _ => match body.specific {
                    SpecificFields::Text { .. } => false,
                    SpecificFields::Basic { .. } | SpecificFields::Message { .. } => {
                        body.basic.id.0.is_none()
                    }
                },
            }
        }
    }
}

impl Flags {
    fn from_fetch(flags: &[FlagFetch<'_>]) -> Self {
        let mut out = Self::default();
        for flag in flags {
            match flag {
                FlagFetch::Flag(Flag::Seen) => out.seen = true,
                FlagFetch::Flag(Flag::Flagged) => out.flagged = true,
                FlagFetch::Flag(Flag::Answered) => out.answered = true,
                FlagFetch::Flag(Flag::Draft) => out.draft = true,
                FlagFetch::Flag(Flag::Deleted) => out.deleted = true,
                _ => {}
            }
        }
        out
    }

    pub(crate) fn to_imap(self) -> Vec<Flag<'static>> {
        [
            (self.seen, Flag::Seen),
            (self.flagged, Flag::Flagged),
            (self.answered, Flag::Answered),
            (self.draft, Flag::Draft),
            (self.deleted, Flag::Deleted),
        ]
        .into_iter()
        .filter_map(|(set, flag)| set.then_some(flag))
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use io_imap::types::{
        body::{BasicFields, Body, Disposition, SinglePartExtensionData},
        core::IString,
    };

    use super::*;

    fn preview_of(raw: &[u8]) -> String {
        let message = MessageParser::new().parse(raw).unwrap();
        preview(message.root())
    }

    #[test]
    fn a_draft_to_send_later_says_when_and_others_say_nothing() {
        let draft = crate::types::Draft {
            from: Address {
                name: None,
                email: "ada@example.org".to_owned(),
            },
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: "Plans".to_owned(),
            text: "Friday".to_owned(),
            html: None,
            in_reply_to: None,
            references: Vec::new(),
            encrypt: false,
            autocrypt: None,
            attachments: Vec::new(),
        };
        let keyring = crate::types::Keyring::default();
        for at in [Some(1_800_000_000), None] {
            let raw = compose::build(&draft, &keyring, at).unwrap();
            let message = MessageParser::new().parse(&raw).unwrap();
            assert_eq!(send_at(message.root()), at);
        }
    }

    #[test]
    fn preview_drops_the_attribution_and_quoted_lines() {
        let raw = b"Subject: Re: x\r\n\r\nOn Wed, 19 Nov 2026 at 21:41, Alice <alice@example.com> wrote:\r\n> Is the boat ready?\r\n> \r\n\r\nYes, it is.\r\n";
        assert_eq!(preview_of(raw), "Yes, it is.");
    }

    #[test]
    fn preview_keeps_answers_between_quotes() {
        let raw =
            b"Subject: Re: x\r\n\r\nAlice wrote:\r\n> First?\r\nOne.\r\n> Second?\r\nTwo.\r\n";
        assert_eq!(preview_of(raw), "One. Two.");
    }

    #[test]
    fn preview_runs_lines_together_with_a_space() {
        let raw = b"Subject: x\r\n\r\nThe boat takes on water.\r\nCount the buckets:\r\n\r\n  three   of them\r\n";
        assert_eq!(
            preview_of(raw),
            "The boat takes on water. Count the buckets: three of them"
        );
    }

    #[test]
    fn preview_shows_no_ciphertext_and_no_armor() {
        let inline =
            b"Content-Type: text/plain\r\n\r\n-----BEGIN PGP MESSAGE-----\r\n\r\nhQEMA\r\n";
        assert_eq!(preview_of(inline), "");
        let mime = b"Content-Type: multipart/encrypted; boundary=b\r\n\r\n--b\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n";
        assert_eq!(preview_of(mime), "");
        let signed = b"Content-Type: text/plain\r\n\r\n-----BEGIN PGP SIGNED MESSAGE-----\r\nHash: SHA512\r\n\r\nSee you there.\r\n-----BEGIN PGP SIGNATURE-----\r\n\r\niHUEARYK\r\n";
        assert_eq!(preview_of(signed), "See you there.");
        assert_eq!(
            preview_of(include_bytes!("../testdata/smime/encrypted.eml")),
            ""
        );
        assert_eq!(
            preview_of(include_bytes!("../testdata/smime/signed.eml")),
            "Signed, not sealed."
        );
    }

    #[test]
    fn preview_is_cut_to_its_length() {
        let raw = format!("Subject: x\r\n\r\n{}", "é".repeat(300));
        assert_eq!(preview_of(raw.as_bytes()).chars().count(), PREVIEW_CHARS);
    }

    #[test]
    fn delivered_to_lists_every_header() {
        let raw = b"Delivered-To: hello@example.com\r\nDelivered-To: Alice@Example.com\r\nSubject: x\r\n\r\nbody";
        let message = MessageParser::new().parse(raw);
        let root = message.as_ref().map(mail_parser::Message::root).unwrap();
        assert_eq!(
            delivered_to(root),
            ["hello@example.com", "Alice@Example.com"]
        );
    }

    /// An `application/` part sent as an attachment, as the server describes it.
    fn attached(subtype: &'static str) -> BodyStructure<'static> {
        BodyStructure::Single {
            body: Body {
                basic: BasicFields {
                    parameter_list: Vec::new(),
                    id: NString(None),
                    description: NString(None),
                    content_transfer_encoding: IString::try_from("base64").unwrap(),
                    size: 1,
                },
                specific: SpecificFields::Basic {
                    r#type: IString::try_from("application").unwrap(),
                    subtype: IString::try_from(subtype).unwrap(),
                },
            },
            extension_data: Some(SinglePartExtensionData {
                md5: NString(None),
                tail: Some(Disposition {
                    disposition: Some((IString::try_from("attachment").unwrap(), Vec::new())),
                    tail: None,
                }),
            }),
        }
    }

    fn text() -> BodyStructure<'static> {
        BodyStructure::Single {
            body: Body {
                basic: BasicFields {
                    parameter_list: Vec::new(),
                    id: NString(None),
                    description: NString(None),
                    content_transfer_encoding: IString::try_from("7bit").unwrap(),
                    size: 1,
                },
                specific: SpecificFields::Text {
                    subtype: IString::try_from("plain").unwrap(),
                    number_of_lines: 1,
                },
            },
            extension_data: None,
        }
    }

    fn multipart(
        subtype: &'static str,
        bodies: Vec<BodyStructure<'static>>,
    ) -> BodyStructure<'static> {
        BodyStructure::Multi {
            bodies: Vec1::try_from(bodies).unwrap(),
            subtype: IString::try_from(subtype).unwrap(),
            extension_data: None,
        }
    }

    #[test]
    fn the_signature_or_encrypted_data_of_the_whole_message_is_no_attachment() {
        assert!(!message_has_attachments(&attached("pkcs7-mime")));
        let encrypted = multipart(
            "encrypted",
            vec![attached("pgp-encrypted"), attached("octet-stream")],
        );
        assert!(!message_has_attachments(&encrypted));
        let signed = multipart("signed", vec![text(), attached("pkcs7-signature")]);
        assert!(!message_has_attachments(&signed));
        let signed_pdf = multipart(
            "signed",
            vec![
                multipart("mixed", vec![text(), attached("pdf")]),
                attached("pgp-signature"),
            ],
        );
        assert!(message_has_attachments(&signed_pdf));
        // Forwarded as a file, it is one.
        let forwarded = multipart("mixed", vec![text(), attached("pkcs7-mime")]);
        assert!(message_has_attachments(&forwarded));
    }
}
