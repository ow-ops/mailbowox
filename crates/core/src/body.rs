use std::collections::{HashMap, HashSet};

use base64::{Engine, engine::general_purpose::STANDARD};
use mail_parser::{Message, MessageParser, MessagePart, MessageRef, PartKind};

use crate::{
    autocrypt,
    error::CoreError,
    pgp,
    sanitize::sanitize_html_with,
    smime::{self, Unwrapped},
    summary,
    types::{
        AttachmentInfo, Draft, Encryption, Gossip, Keyring, MessageBody, OutgoingAttachment,
        SignatureCheck,
    },
};

pub(crate) fn message_body(
    uid: u32,
    raw: &[u8],
    allow_remote: bool,
    keyring: &Keyring,
) -> Result<MessageBody, CoreError> {
    let message = parse(raw)?;
    let root = message.root();
    let opened = open(&message, keyring);
    let list_unsubscribe = root.headers().list_unsubscribe().map_or_default(|urls| {
        urls.mailboxes()
            .filter_map(|url| url.address().map(Into::into))
            .collect()
    });
    let list_unsubscribe_one_click = root
        .headers()
        .get("List-Unsubscribe-Post")
        .and_then(|header| header.value().as_text())
        .is_some_and(|value| {
            value
                .trim()
                .eq_ignore_ascii_case("List-Unsubscribe=One-Click")
        });
    let inner;
    let shown = match &opened.content {
        Content::Same => &message,
        Content::Inner(entity) => {
            inner = parse(entity)?;
            &inner
        }
        Content::Unreadable => {
            return Ok(MessageBody {
                uid,
                html: None,
                text: None,
                has_remote_content: false,
                blocked_remote: 0,
                trackers: Vec::new(),
                attachments: Vec::new(),
                list_unsubscribe,
                list_unsubscribe_one_click,
                encryption: opened.encryption,
                signature: None,
                gossip: Vec::new(),
            });
        }
    };
    let shown_root = shown.root();

    let html = shown_root
        .html_body()
        .find(|part| matches!(part.kind(), PartKind::Html))
        .and_then(|part| part.text())
        .map(|html| {
            sanitize_html_with(
                &html,
                allow_remote && !opened.malleable,
                inline_images(shown),
            )
        });

    let mut attachments = attachments(shown_root, html.as_ref().map(|html| &html.shown));
    if !matches!(opened.content, Content::Same) {
        // The server holds the parts encrypted or wrapped, under other numbers.
        for attachment in &mut attachments {
            attachment.section = None;
        }
    }
    Ok(MessageBody {
        uid,
        text: shown_root.body_text(0).map(Into::into),
        // Malleable mail never loads remote content, so offering it would do nothing.
        has_remote_content: !opened.malleable
            && html.as_ref().is_some_and(|html| html.has_remote_content),
        blocked_remote: html.as_ref().map_or(0, |html| html.blocked_remote),
        trackers: html
            .as_ref()
            .map_or_else(Vec::new, |html| html.trackers.clone()),
        html: html.map(|html| html.html),
        attachments,
        list_unsubscribe,
        list_unsubscribe_one_click,
        encryption: opened.encryption,
        signature: opened.signature,
        gossip: opened.gossip,
    })
}

pub(crate) fn attachment(raw: &[u8], index: u32, keyring: &Keyring) -> Result<Vec<u8>, CoreError> {
    read(raw, keyring, |_, shown, _| {
        let part = shown
            .part(index)
            .ok_or_else(|| CoreError::not_found(format!("no part {index}")))?;
        Ok(part.decoded().into_owned())
    })
}

/// A draft `compose::build` saved, back as the composer gave it.
pub(crate) fn draft(raw: &[u8], keyring: &Keyring) -> Result<Draft, CoreError> {
    read(raw, keyring, |message, shown, opened| {
        let headers = message.root();
        let shown = shown.root();
        let from = summary::addresses(headers.from())
            .into_iter()
            .next()
            .ok_or_else(|| CoreError::invalid("the draft has no sender"))?;
        Ok(Draft {
            from,
            to: summary::addresses(headers.to()),
            cc: summary::addresses(headers.cc()),
            bcc: summary::addresses(headers.bcc()),
            subject: headers.subject().unwrap_or_default().to_owned(),
            text: shown.body_text(0).map_or_default(Into::into),
            html: shown
                .html_body()
                .find(|part| matches!(part.kind(), PartKind::Html))
                .and_then(|part| part.text())
                .map(Into::into),
            in_reply_to: headers
                .in_reply_to()
                .and_then(|ids| ids.first())
                .map(str::to_owned),
            references: headers
                .references()
                .map_or_default(|ids| ids.iter().map(str::to_owned).collect()),
            encrypt: opened.encryption == Encryption::Decrypted,
            autocrypt: None,
            attachments: shown
                .attachments()
                .map(|part| {
                    let info = info(&part);
                    OutgoingAttachment {
                        filename: info.filename.unwrap_or_default(),
                        mime_type: info.mime_type,
                        data: part.decoded().into_owned(),
                    }
                })
                .collect(),
        })
    })
}

/// Hands `use_it` the message, what its keys show of it (itself, or what was
/// encrypted or signed as one inside it) and how it was opened.
fn read<T>(
    raw: &[u8],
    keyring: &Keyring,
    use_it: impl FnOnce(&Message<'_>, &Message<'_>, &Opened) -> Result<T, CoreError>,
) -> Result<T, CoreError> {
    let message = parse(raw)?;
    let opened = open(&message, keyring);
    match &opened.content {
        Content::Same => use_it(&message, &message, &opened),
        Content::Inner(entity) => use_it(&message, &parse(entity)?, &opened),
        Content::Unreadable => Err(CoreError::not_found("the message is encrypted")),
    }
}

pub(crate) fn parse(raw: &[u8]) -> Result<Message<'_>, CoreError> {
    MessageParser::new()
        .parse(raw)
        .ok_or_else(|| CoreError::protocol("the message could not be parsed"))
}

/// What a message shows once the account's keys have opened it.
struct Opened {
    encryption: Encryption,
    signature: Option<SignatureCheck>,
    content: Content,
    /// See `Unwrapped::Decrypted`.
    malleable: bool,
    gossip: Vec<Gossip>,
}

impl Opened {
    const PLAIN: Self = Self {
        encryption: Encryption::None,
        signature: None,
        content: Content::Same,
        malleable: false,
        gossip: Vec::new(),
    };
    const UNDECRYPTABLE: Self = Self {
        encryption: Encryption::Undecryptable,
        signature: None,
        content: Content::Unreadable,
        malleable: false,
        gossip: Vec::new(),
    };
}

enum Content {
    Same,
    /// A MIME entity, read in place of the message: its parts were encrypted
    /// or signed as one.
    Inner(Vec<u8>),
    Unreadable,
}

struct Keys {
    pgp: pgp::Keys,
    smime: smime::Keys,
}

/// PGP/MIME (RFC 3156), S/MIME (RFC 8551), or the inline OpenPGP older
/// clients put in a plain text message. Only the message as a whole counts,
/// so an encrypted or signed part next to readable ones changes nothing.
fn open(message: &Message<'_>, keyring: &Keyring) -> Opened {
    let keys = Keys {
        pgp: pgp::Keys::new(keyring),
        smime: smime::Keys::new(keyring),
    };
    let root = message.root();
    let sender = root
        .headers()
        .from()
        .and_then(|from| {
            from.first()
                .and_then(|address| address.address())
                .map(str::to_lowercase)
        })
        .unwrap_or_default();
    let part = root.root_part();
    let Some((ctype, subtype)) = media_type(&part) else {
        return Opened::PLAIN;
    };
    let protocol = part
        .content_type()
        .and_then(|content_type| content_type.attribute("protocol"))
        .unwrap_or_default();
    match (ctype.as_str(), subtype.as_str()) {
        ("multipart", "encrypted")
            if protocol.eq_ignore_ascii_case("application/pgp-encrypted") =>
        {
            let decrypted = part
                .children()
                .nth(1)
                .and_then(|data| pgp::decrypt(&data.decoded(), &keys.pgp, &sender));
            let Some((entity, signature)) = decrypted else {
                return Opened::UNDECRYPTABLE;
            };
            let gossip = gossip(root, &entity);
            let (entity, signature) = signed_inside(entity, signature, &keys, &sender);
            Opened {
                encryption: Encryption::Decrypted,
                signature,
                content: Content::Inner(entity),
                malleable: false,
                gossip,
            }
        }
        ("multipart", "signed") => {
            signed(part, &keys, &sender).map_or(Opened::PLAIN, |(entity, check)| Opened {
                encryption: Encryption::None,
                signature: Some(check),
                content: Content::Inner(entity),
                malleable: false,
                gossip: Vec::new(),
            })
        }
        ("application", "pkcs7-mime" | "x-pkcs7-mime") => pkcs7(&part.decoded(), &keys, &sender),
        ("text", "plain") => {
            let text = part.text().unwrap_or_default();
            if text.contains("-----BEGIN PGP MESSAGE-----") {
                pgp::decrypt(text.as_bytes(), &keys.pgp, &sender).map_or(
                    Opened::UNDECRYPTABLE,
                    |(plaintext, signature)| Opened {
                        encryption: Encryption::Decrypted,
                        signature,
                        content: Content::Inner(text_entity(&String::from_utf8_lossy(&plaintext))),
                        malleable: false,
                        gossip: Vec::new(),
                    },
                )
            } else if text.contains("-----BEGIN PGP SIGNED MESSAGE-----") {
                pgp::verify_cleartext(&text, &keys.pgp, &sender).map_or(
                    Opened::PLAIN,
                    |(text, check)| Opened {
                        encryption: Encryption::None,
                        signature: Some(check),
                        content: Content::Inner(text_entity(&text)),
                        malleable: false,
                        gossip: Vec::new(),
                    },
                )
            } else {
                Opened::PLAIN
            }
        }
        _ => Opened::PLAIN,
    }
}

/// What the `Autocrypt-Gossip` headers at the root of `payload`, decrypted
/// from `message`, give of the keys of its `To`, `Cc` and `Reply-To`.
fn gossip(message: MessageRef<'_>, payload: &[u8]) -> Vec<Gossip> {
    let Ok(payload) = parse(payload) else {
        return Vec::new();
    };
    let headers = message.headers();
    let recipients: Vec<String> = [headers.to(), headers.cc(), headers.reply_to()]
        .into_iter()
        .flatten()
        .flat_map(|list| list.mailboxes().filter_map(|mailbox| mailbox.address()))
        .map(str::to_lowercase)
        .collect();
    let values = payload
        .root()
        .headers()
        .all("Autocrypt-Gossip")
        .filter_map(|header| header.value().as_text());
    autocrypt::gossip(values, &recipients)
}

/// An `application/pkcs7-mime` message.
fn pkcs7(data: &[u8], keys: &Keys, sender: &str) -> Opened {
    match smime::unwrap(data, &keys.smime, sender) {
        None => Opened::PLAIN,
        Some(Unwrapped::Undecryptable) => Opened::UNDECRYPTABLE,
        Some(Unwrapped::Signed { entity, check }) => Opened {
            encryption: Encryption::None,
            signature: Some(check),
            content: Content::Inner(entity),
            malleable: false,
            gossip: Vec::new(),
        },
        Some(Unwrapped::Decrypted { entity, malleable }) => {
            let (entity, signature) = signed_inside(entity, None, keys, sender);
            Opened {
                encryption: Encryption::Decrypted,
                signature,
                content: Content::Inner(entity),
                malleable,
                gossip: Vec::new(),
            }
        }
    }
}

/// A decrypted entity signed as a MIME entity of its own before it was
/// encrypted: the part it signed, and the check of its signature unless the
/// encryption carried one.
fn signed_inside(
    entity: Vec<u8>,
    signature: Option<SignatureCheck>,
    keys: &Keys,
    sender: &str,
) -> (Vec<u8>, Option<SignatureCheck>) {
    let found = parse(&entity).ok().and_then(|inner| {
        let part = inner.root().root_part();
        match media_type(&part) {
            Some((ctype, subtype))
                if ctype == "application"
                    && matches!(subtype.as_str(), "pkcs7-mime" | "x-pkcs7-mime") =>
            {
                match smime::unwrap(&part.decoded(), &keys.smime, sender) {
                    Some(Unwrapped::Signed { entity, check }) => Some((entity, check)),
                    _ => None,
                }
            }
            _ => signed(part, keys, sender),
        }
    });
    match found {
        Some((part, check)) => (part, signature.or(Some(check))),
        None => (entity, signature),
    }
}

/// The signed part of a `multipart/signed` part, OpenPGP or S/MIME, as it
/// stands between the boundaries, and the check of its signature.
fn signed(part: MessagePart<'_>, keys: &Keys, sender: &str) -> Option<(Vec<u8>, SignatureCheck)> {
    let content_type = part.content_type()?;
    let signed = content_type.ctype().eq_ignore_ascii_case("multipart")
        && content_type.subtype()?.eq_ignore_ascii_case("signed");
    if !signed {
        return None;
    }
    let protocol = content_type.attribute("protocol")?.to_ascii_lowercase();
    let mut children = part.children();
    let content = children.next()?.raw();
    let signature = children.next()?.decoded();
    let check = match protocol.as_str() {
        "application/pgp-signature" => pgp::verify_detached(content, &signature, &keys.pgp, sender),
        "application/pkcs7-signature" | "application/x-pkcs7-signature" => {
            smime::verify_detached(content, &signature, &keys.smime, sender)
        }
        _ => return None,
    };
    Some((content.to_vec(), check))
}

/// The part's type and subtype, lower-cased.
pub(crate) fn media_type(part: &MessagePart<'_>) -> Option<(String, String)> {
    let content_type = part.content_type()?;
    Some((
        content_type.ctype().to_ascii_lowercase(),
        content_type
            .subtype()
            .unwrap_or_default()
            .to_ascii_lowercase(),
    ))
}

fn text_entity(text: &str) -> Vec<u8> {
    format!("Content-Type: text/plain; charset=utf-8\r\n\r\n{text}").into_bytes()
}

/// The images a body can show by `cid:`, as `data:` URLs by Content-ID. The reader has no
/// other way to reach a part of the message.
fn inline_images(message: &Message<'_>) -> HashMap<String, String> {
    message
        .parts()
        .filter_map(|part| {
            let info = info(&part);
            let id = info
                .content_id
                .filter(|_| info.mime_type.starts_with("image/"))?;
            let data = STANDARD.encode(part.decoded());
            Some((id, format!("data:{};base64,{data}", info.mime_type)))
        })
        .collect()
}

/// The downloadable parts plus the images an HTML body shows inline.
fn attachments(root: MessageRef<'_>, shown: Option<&HashSet<String>>) -> Vec<AttachmentInfo> {
    let inline_media = root
        .html_body()
        .filter(|part| !matches!(part.kind(), PartKind::Html | PartKind::Text));

    let mut infos: Vec<AttachmentInfo> = Vec::new();
    for part in root.attachments().chain(inline_media) {
        if infos.iter().all(|info| info.index != part.id()) {
            let mut info = info(&part);
            // Not the part's own disposition: iPhone Mail marks a photo inline in a plain-text message.
            info.inline = shown
                .zip(info.content_id.as_ref())
                .is_some_and(|(shown, id)| shown.contains(id));
            infos.push(info);
        }
    }
    infos
}

fn info(part: &MessagePart<'_>) -> AttachmentInfo {
    let mime_type = part.content_type().map_or_else(
        || "application/octet-stream".to_owned(),
        |ct| {
            ct.subtype().map_or_else(
                || ct.ctype().to_owned(),
                |subtype| format!("{}/{subtype}", ct.ctype()),
            )
        },
    );
    AttachmentInfo {
        index: part.id(),
        filename: part.attachment_name().map(str::to_owned),
        mime_type: mime_type.to_ascii_lowercase(),
        size: u32::try_from(part.decoded_len()).unwrap_or(u32::MAX),
        content_id: part
            .content_id()
            .map(|id| id.trim_matches(['<', '>']).to_owned()),
        inline: false,
        section: section(part),
    }
}

/// The part's number in each multipart on the way down to it (RFC 3501 6.4.5).
fn section(part: &MessagePart<'_>) -> Option<String> {
    if part.message().id() != 0 {
        return None;
    }
    let mut numbers = Vec::new();
    let mut current = *part;
    while let Some(parent) = current.parent() {
        let position = parent
            .children()
            .position(|child| child.id() == current.id())?;
        numbers.push((position + 1).to_string());
        current = parent;
    }
    numbers.reverse();
    (!numbers.is_empty()).then(|| numbers.join("."))
}

/// The content of a part fetched alone, from its MIME header and its body as
/// the server sent them. `None` when it is not the part `expected` describes:
/// the server and the parser may number a malformed message differently.
pub(crate) fn lone_part(
    mime_header: &[u8],
    body: &[u8],
    expected: &AttachmentInfo,
) -> Option<Vec<u8>> {
    let raw = [mime_header, body].concat();
    let message = MessageParser::new().parse(&raw)?;
    let part = message.root().root_part();
    let found = info(&part);
    let same = found.filename == expected.filename
        && found.mime_type == expected.mime_type
        && found.content_id == expected.content_id
        && found.size == expected.size;
    same.then(|| part.decoded().into_owned())
}

#[cfg(test)]
mod tests {
    use super::message_body;
    use crate::types::Keyring;

    #[test]
    fn a_part_is_numbered_through_each_multipart_down_to_it() {
        let raw = concat!(
            "Subject: nested\r\n",
            "Content-Type: multipart/mixed; boundary=a\r\n\r\n",
            "--a\r\nContent-Type: multipart/related; boundary=b\r\n\r\n",
            "--b\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:logo\">\r\n",
            "--b\r\nContent-Type: image/png\r\nContent-ID: <logo>\r\n\r\nPNG\r\n",
            "--b--\r\n",
            "--a\r\nContent-Type: application/pdf; name=report.pdf\r\n",
            "Content-Disposition: attachment; filename=report.pdf\r\n\r\nPDF\r\n",
            "--a--\r\n",
        );
        let body = message_body(1, raw.as_bytes(), false, &Keyring::default()).expect("a body");
        let section = |mime_type: &str| {
            body.attachments
                .iter()
                .find(|attachment| attachment.mime_type == mime_type)
                .and_then(|attachment| attachment.section.clone())
        };
        assert_eq!(section("image/png").as_deref(), Some("1.2"));
        assert_eq!(section("application/pdf").as_deref(), Some("2"));

        let alone = message_body(
            1,
            b"Subject: x\r\nContent-Type: application/pdf\r\n\r\nPDF",
            false,
            &Keyring::default(),
        )
        .expect("a body");
        assert!(
            alone
                .attachments
                .iter()
                .all(|attachment| attachment.section.is_none())
        );
    }

    #[test]
    fn an_inline_image_is_shown_from_the_message_itself() {
        let raw = concat!(
            "Subject: logo\r\n",
            "Content-Type: multipart/related; boundary=b\r\n\r\n",
            "--b\r\nContent-Type: text/html\r\n\r\n",
            "<p>hi</p><img src=\"cid:logo@example\">\r\n",
            "--b\r\nContent-Type: image/png\r\nContent-ID: <logo@example>\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\niVBORw==\r\n",
            "--b--\r\n",
        );
        let body = message_body(1, raw.as_bytes(), false, &Keyring::default()).expect("a body");
        let html = body.html.expect("html");
        assert!(
            html.contains(r#"src="data:image/png;base64,iVBORw==""#),
            "{html}"
        );
        assert_eq!(body.blocked_remote, 0);
        assert!(body.attachments.iter().all(|attachment| attachment.inline));
    }

    #[test]
    fn an_image_marked_inline_that_no_html_shows_is_an_attachment() {
        let plain = concat!(
            "Subject: photo\r\n",
            "Content-Type: multipart/mixed; boundary=b\r\n\r\n",
            "--b\r\nContent-Type: text/plain\r\n\r\nSee the photo.\r\n",
            "--b\r\nContent-Type: image/png; name=image.png\r\n",
            "Content-Disposition: inline; filename=image.png\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\niVBORw==\r\n",
            "--b--\r\n",
        );
        let unused = concat!(
            "Subject: logo\r\n",
            "Content-Type: multipart/related; boundary=b\r\n\r\n",
            "--b\r\nContent-Type: text/html\r\n\r\n<p>hi</p>\r\n",
            "--b\r\nContent-Type: image/png\r\nContent-ID: <logo@example>\r\n",
            "Content-Disposition: inline\r\n",
            "Content-Transfer-Encoding: base64\r\n\r\niVBORw==\r\n",
            "--b--\r\n",
        );
        for raw in [plain, unused] {
            let body = message_body(1, raw.as_bytes(), false, &Keyring::default()).expect("a body");
            let image = body
                .attachments
                .iter()
                .find(|attachment| attachment.mime_type == "image/png")
                .expect("the image");
            assert!(!image.inline, "{raw}");
        }
    }

    #[test]
    fn a_list_offering_one_click_unsubscription_says_so() {
        let raw = concat!(
            "Subject: news\r\n",
            "List-Unsubscribe: <mailto:leave@list.example?subject=stop>, <https://list.example/u?id=1>\r\n",
            "List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n",
            "Content-Type: text/plain\r\n\r\nhi\r\n",
        );
        let body = message_body(1, raw.as_bytes(), false, &Keyring::default()).expect("a body");
        assert_eq!(
            body.list_unsubscribe,
            [
                "mailto:leave@list.example?subject=stop",
                "https://list.example/u?id=1"
            ]
        );
        assert!(body.list_unsubscribe_one_click);

        let plain = message_body(
            1,
            b"Subject: x\r\nList-Unsubscribe: <https://list.example/u>\r\n\r\nhi",
            false,
            &Keyring::default(),
        )
        .expect("a body");
        assert!(!plain.list_unsubscribe_one_click);
    }

    mod pgp {
        use super::message_body;
        use crate::{
            body::attachment,
            pgp::import_secret,
            types::{Encryption, Keyring, SignatureCheck, SignatureStatus},
        };

        const ALICE: &str = include_str!("../testdata/pgp/alice.pub.asc");
        const ALICE_FINGERPRINT: &str = "A32855B50B41FB7CE5019F1FF56BDC92FDC0DAA7";

        /// Bob's key, as GnuPG exported it under a passphrase.
        fn bob() -> String {
            let keys = import_secret(
                include_bytes!("../testdata/pgp/bob.sec.asc"),
                "bob passphrase",
            )
            .expect("the passphrase opens it");
            keys[0].armored.clone()
        }

        fn keyring(secret: &[String], public: &[&str]) -> Keyring {
            Keyring {
                secret: secret.to_vec(),
                public: public.iter().map(|key| (*key).to_owned()).collect(),
            }
        }

        fn signed_by_alice(status: SignatureStatus) -> SignatureCheck {
            SignatureCheck {
                status,
                fingerprint: Some(ALICE_FINGERPRINT.to_owned()),
                certificate: None,
            }
        }

        #[test]
        fn mail_encrypted_and_signed_by_gnupg_opens_with_its_attachment() {
            let raw = include_bytes!("../testdata/pgp/encrypted-signed.eml");
            let keys = keyring(&[bob()], &[ALICE]);
            let body = message_body(1, raw, false, &keys).expect("a body");
            assert_eq!(body.encryption, Encryption::Decrypted);
            assert_eq!(
                body.signature,
                Some(signed_by_alice(SignatureStatus::Valid))
            );
            assert_eq!(
                body.text.as_deref().map(str::trim),
                Some("Meet at noon, Bob.")
            );
            let [pdf] = body.attachments.as_slice() else {
                panic!("one attachment: {:?}", body.attachments);
            };
            assert_eq!(pdf.filename.as_deref(), Some("plan.pdf"));
            assert_eq!(pdf.section, None);
            assert_eq!(attachment(raw, pdf.index, &keys).expect("the part"), b"PDF");

            let unknown = message_body(1, raw, false, &keyring(&[bob()], &[])).expect("a body");
            assert_eq!(
                unknown.signature,
                Some(SignatureCheck {
                    status: SignatureStatus::UnknownKey,
                    fingerprint: None,
                    certificate: None
                })
            );
        }

        #[test]
        fn mail_encrypted_to_another_key_shows_nothing_of_itself() {
            let raw = include_bytes!("../testdata/pgp/encrypted-signed.eml");
            let body = message_body(1, raw, false, &Keyring::default()).expect("a body");
            assert_eq!(body.encryption, Encryption::Undecryptable);
            assert_eq!((body.text, body.html, body.signature), (None, None, None));
            assert_eq!(body.attachments, []);
            attachment(raw, 1, &Keyring::default()).unwrap_err();
        }

        #[test]
        fn ciphertext_changed_in_transit_gives_no_plaintext() {
            let raw = include_str!("../testdata/pgp/inline-encrypted.eml");
            let line = raw
                .lines()
                .skip_while(|line| !line.starts_with("-----BEGIN PGP MESSAGE"))
                .nth(3)
                .expect("a line of ciphertext");
            let changed = raw.replacen(line, &line.chars().rev().collect::<String>(), 1);
            let body = message_body(1, changed.as_bytes(), false, &keyring(&[bob()], &[]))
                .expect("a body");
            assert_eq!(body.encryption, Encryption::Undecryptable);
            assert_eq!(body.text, None);
        }

        #[test]
        fn a_signature_holds_for_its_sender_and_breaks_with_the_content() {
            let raw = include_str!("../testdata/pgp/signed.eml");
            let keys = keyring(&[], &[ALICE]);
            let body = message_body(1, raw.as_bytes(), false, &keys).expect("a body");
            assert_eq!(body.encryption, Encryption::None);
            assert_eq!(
                body.signature,
                Some(signed_by_alice(SignatureStatus::Valid))
            );
            assert_eq!(
                body.text.as_deref().map(str::trim),
                Some("Signed, not sealed.")
            );

            let changed = raw.replace("not sealed", "not sealer");
            let body = message_body(1, changed.as_bytes(), false, &keys).expect("a body");
            assert_eq!(
                body.signature,
                Some(signed_by_alice(SignatureStatus::Invalid))
            );

            let forged = raw.replace(
                "From: Alice <alice@example.org>",
                "From: <mallory@example.org>",
            );
            let body = message_body(1, forged.as_bytes(), false, &keys).expect("a body");
            assert_eq!(
                body.signature,
                Some(signed_by_alice(SignatureStatus::OtherSigner))
            );
        }

        #[test]
        fn inline_mail_from_older_clients_opens_too() {
            let encrypted = include_bytes!("../testdata/pgp/inline-encrypted.eml");
            let body = message_body(1, encrypted, false, &keyring(&[bob()], &[])).expect("a body");
            assert_eq!(body.encryption, Encryption::Decrypted);
            assert_eq!(body.text.as_deref().map(str::trim), Some("Lunch is on me."));

            let clearsigned = include_bytes!("../testdata/pgp/clearsigned.eml");
            let body =
                message_body(1, clearsigned, false, &keyring(&[], &[ALICE])).expect("a body");
            assert_eq!(
                body.signature,
                Some(signed_by_alice(SignatureStatus::Valid))
            );
            assert_eq!(body.text.as_deref().map(str::trim), Some("See you there."));
        }
    }

    mod smime {
        use super::message_body;
        use crate::{
            smime::import_secret,
            types::{Encryption, Keyring, SignatureStatus},
        };

        const ADA: &str = include_str!("../testdata/smime/ada.pem");

        fn bob() -> Keyring {
            let keys = import_secret(include_bytes!("../testdata/smime/bob.p12"), "bob-password")
                .expect("the password opens it");
            Keyring {
                secret: keys.into_iter().map(|key| key.armored).collect(),
                public: vec![ADA.to_owned()],
            }
        }

        #[test]
        fn mail_encrypted_with_cbc_opens_but_never_loads_remote_content() {
            let raw = include_bytes!("../testdata/smime/encrypted.eml");
            let body = message_body(1, raw, true, &bob()).expect("a body");
            assert_eq!(body.encryption, Encryption::Decrypted);
            let html = body.html.expect("html");
            assert!(html.contains("Sealed."), "{html}");
            assert!(!html.contains("tracker.example"), "{html}");
            assert!(!body.has_remote_content);
            assert_eq!(body.attachments, []);

            let locked = message_body(1, raw, true, &Keyring::default()).expect("a body");
            assert_eq!(locked.encryption, Encryption::Undecryptable);
            assert_eq!((locked.html, locked.text), (None, None));
        }

        #[test]
        fn mail_signed_then_encrypted_with_gcm_shows_its_signature() {
            let raw = include_bytes!("../testdata/smime/encrypted-signed.eml");
            let body = message_body(1, raw, true, &bob()).expect("a body");
            assert_eq!(body.encryption, Encryption::Decrypted);
            let signature = body.signature.expect("a signature");
            assert_eq!(signature.status, SignatureStatus::Valid);
            assert_eq!(signature.certificate.as_deref(), Some(ADA));
            // Authenticated encryption can't be altered: what it loads is the sender's.
            assert!(body.html.expect("html").contains("tracker.example"));

            let triple_des = include_bytes!("../testdata/smime/encrypted-3des.eml");
            let body = message_body(1, triple_des, false, &bob()).expect("a body");
            assert_eq!(
                body.text.as_deref().map(str::trim),
                Some("Signed, not sealed.")
            );
        }

        #[test]
        fn a_signature_holds_once_its_certificate_is_trusted_and_breaks_with_the_content() {
            let detached = include_str!("../testdata/smime/signed.eml");
            let opaque = include_str!("../testdata/smime/opaque-signed.eml");
            for raw in [detached, opaque] {
                let body =
                    message_body(1, raw.as_bytes(), false, &Keyring::default()).expect("a body");
                assert_eq!(
                    body.text.as_deref().map(str::trim),
                    Some("Signed, not sealed.")
                );
                let signature = body.signature.expect("a signature");
                assert_eq!(signature.status, SignatureStatus::Untrusted);
                let accepted = Keyring {
                    secret: Vec::new(),
                    public: signature.certificate.into_iter().collect(),
                };
                let status = |raw: &str| {
                    message_body(1, raw.as_bytes(), false, &accepted)
                        .expect("a body")
                        .signature
                        .map(|signature| signature.status)
                };
                assert_eq!(status(raw), Some(SignatureStatus::Valid));
                let forged =
                    raw.replace("From: Ada <ada@example.org>", "From: <mallory@example.org>");
                assert_eq!(status(&forged), Some(SignatureStatus::OtherSigner));
            }
            let changed = detached.replace("not sealed", "not sealer");
            let body = message_body(1, changed.as_bytes(), false, &bob()).expect("a body");
            assert_eq!(
                body.signature.map(|signature| signature.status),
                Some(SignatureStatus::Invalid)
            );
        }

        #[test]
        fn a_signature_over_sha1_does_not_hold() {
            let raw = include_bytes!("../testdata/smime/sha1-signed.eml");
            let body = message_body(1, raw, false, &bob()).expect("a body");
            assert_eq!(
                body.signature.map(|signature| signature.status),
                Some(SignatureStatus::Invalid)
            );
        }
    }
}
