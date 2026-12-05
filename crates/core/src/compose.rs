use mail_builder::{
    MessageBuilder,
    headers::{address::Address as MimeAddress, content_type::ContentType},
    mime::{BodyPart, MimePart},
};

use crate::{
    error::CoreError,
    pgp::{self, Keys},
    types::{Address, Draft},
};

/// A copy for the server to deliver, and the addresses it goes to.
pub(crate) struct Delivery {
    pub(crate) raw: Vec<u8>,
    pub(crate) recipients: Vec<String>,
}

pub(crate) struct Outgoing {
    /// Filed in Sent: it keeps the Bcc list.
    pub(crate) sent: Vec<u8>,
    pub(crate) deliveries: Vec<Delivery>,
}

/// The message as one copy, the Bcc list included: a draft, or plain mail to
/// send. An encrypted one opens with the sender's keys only.
pub(crate) fn build(draft: &Draft, keys: &Keys) -> Result<Vec<u8>, CoreError> {
    let message_id = message_id(draft)?;
    if !draft.encrypt {
        return write(with_body(headers(draft, &message_id, true), draft));
    }
    let encrypted = pgp::encrypt(content(draft)?, &[], keys)?;
    write(headers(draft, &message_id, true).body(pgp_mime(&encrypted)))
}

/// What sending `draft` hands the server. Encrypted, To and Cc share one copy,
/// and each Bcc recipient gets one encrypted to their keys and the sender's: a
/// copy names the keys it was encrypted to, which would show the Bcc list.
pub(crate) fn outgoing(draft: &Draft, keys: &Keys) -> Result<Outgoing, CoreError> {
    let emails = |addresses: &[&Address]| addresses.iter().map(|a| a.email.clone()).collect();
    let shown: Vec<&Address> = draft.to.iter().chain(&draft.cc).collect();
    let hidden: Vec<&Address> = draft.bcc.iter().collect();
    if !draft.encrypt {
        let raw = build(draft, keys)?;
        let all: Vec<&Address> = shown.iter().chain(&hidden).copied().collect();
        return Ok(Outgoing {
            deliveries: vec![Delivery {
                raw: raw.clone(),
                recipients: emails(&all),
            }],
            sent: raw,
        });
    }
    let message_id = message_id(draft)?;
    let content = content(draft)?;
    let encrypted = pgp::encrypt(
        content.clone(),
        &keys.recipients(shown.iter().map(|a| a.email.as_str()))?,
        keys,
    )?;
    let mut deliveries = Vec::new();
    if !shown.is_empty() {
        deliveries.push(Delivery {
            raw: write(headers(draft, &message_id, false).body(pgp_mime(&encrypted)))?,
            recipients: emails(&shown),
        });
    }
    for address in &hidden {
        let copy = pgp::encrypt(
            content.clone(),
            &keys.recipients([address.email.as_str()])?,
            keys,
        )?;
        deliveries.push(Delivery {
            raw: write(headers(draft, &message_id, false).body(pgp_mime(&copy)))?,
            recipients: vec![address.email.clone()],
        });
    }
    Ok(Outgoing {
        sent: write(headers(draft, &message_id, true).body(pgp_mime(&encrypted)))?,
        deliveries,
    })
}

fn message_id(draft: &Draft) -> Result<String, CoreError> {
    let domain = draft
        .from
        .email
        .rsplit_once('@')
        .map(|(_, domain)| domain)
        .ok_or_else(|| CoreError::invalid("the sender address has no domain"))?;
    // A random id, so the device's host name never leaks into headers.
    Ok(format!("{}@{domain}", uuid::Uuid::new_v4()))
}

fn headers<'x>(draft: &'x Draft, message_id: &str, with_bcc: bool) -> MessageBuilder<'x> {
    let mut builder = MessageBuilder::new()
        .message_id(message_id.to_owned())
        .from(mime_address(&draft.from))
        .subject(draft.subject.as_str());
    if !draft.to.is_empty() {
        builder = builder.to(mime_addresses(&draft.to));
    }
    if !draft.cc.is_empty() {
        builder = builder.cc(mime_addresses(&draft.cc));
    }
    if with_bcc && !draft.bcc.is_empty() {
        builder = builder.bcc(mime_addresses(&draft.bcc));
    }
    if let Some(parent) = &draft.in_reply_to {
        builder = builder.in_reply_to(parent.as_str());
    }
    if !draft.references.is_empty() {
        builder = builder.references(draft.references.clone());
    }
    builder
}

fn with_body<'x>(mut builder: MessageBuilder<'x>, draft: &'x Draft) -> MessageBuilder<'x> {
    builder = builder.text_body(draft.text.as_str());
    if let Some(html) = &draft.html {
        builder = builder.html_body(html.as_str());
    }
    for attachment in &draft.attachments {
        builder = builder.attachment(
            attachment.mime_type.as_str(),
            attachment.filename.as_str(),
            attachment.data.as_slice(),
        );
    }
    builder
}

/// The body as a MIME entity of its own, what gets encrypted.
fn content(draft: &Draft) -> Result<Vec<u8>, CoreError> {
    let mut entity = Vec::new();
    with_body(MessageBuilder::new(), draft)
        .write_body(&mut entity)
        .map_err(CoreError::protocol)?;
    Ok(entity)
}

/// RFC 3156 `multipart/encrypted`, the armored message as its second part.
fn pgp_mime(armored: &str) -> MimePart<'_> {
    MimePart::new(
        ContentType::new("multipart/encrypted").attribute("protocol", "application/pgp-encrypted"),
        vec![
            MimePart::new(
                "application/pgp-encrypted",
                BodyPart::Binary(b"Version: 1\r\n".into()),
            )
            .transfer_encoding("7bit"),
            MimePart::new(
                ContentType::new("application/octet-stream").attribute("name", "encrypted.asc"),
                BodyPart::Binary(armored.as_bytes().into()),
            )
            .transfer_encoding("7bit")
            .inline(),
        ],
    )
}

fn write(builder: MessageBuilder<'_>) -> Result<Vec<u8>, CoreError> {
    builder.write_to_vec().map_err(CoreError::protocol)
}

fn mime_address(address: &Address) -> MimeAddress<'_> {
    address.name.as_ref().map_or_else(
        || address.email.as_str().into(),
        |name| (name.as_str(), address.email.as_str()).into(),
    )
}

fn mime_addresses(addresses: &[Address]) -> MimeAddress<'_> {
    addresses
        .iter()
        .map(mime_address)
        .collect::<Vec<_>>()
        .into()
}

#[cfg(test)]
mod tests {
    use super::{build, outgoing};
    use crate::{
        body::message_body,
        pgp::{Keys, generate, read_public},
        types::{
            Address, Draft, Encryption, Keyring, MessageBody, OutgoingAttachment, PgpKey,
            SignatureStatus,
        },
    };

    fn address(email: &str) -> Address {
        Address {
            name: None,
            email: email.to_owned(),
        }
    }

    fn draft(to: &[&str], bcc: &[&str]) -> Draft {
        Draft {
            from: address("ada@example.org"),
            to: to.iter().map(|email| address(email)).collect(),
            cc: Vec::new(),
            bcc: bcc.iter().map(|email| address(email)).collect(),
            subject: "Plans".to_owned(),
            text: "See you Friday".to_owned(),
            html: None,
            in_reply_to: None,
            references: Vec::new(),
            encrypt: true,
            attachments: vec![OutgoingAttachment {
                filename: "map.pdf".to_owned(),
                mime_type: "application/pdf".to_owned(),
                data: b"%PDF".to_vec(),
            }],
        }
    }

    fn key(email: &str) -> PgpKey {
        generate(&format!("<{email}>")).unwrap()
    }

    fn public(key: &PgpKey) -> String {
        read_public(key.armored.as_bytes())
            .unwrap()
            .remove(0)
            .armored
    }

    /// What `secret` makes of `raw`, checking signatures with `signer`'s key.
    fn read(raw: &[u8], secret: &PgpKey, signer: &PgpKey) -> MessageBody {
        let keyring = Keyring {
            secret: vec![secret.armored.clone()],
            public: vec![public(signer)],
        };
        message_body(1, raw, false, &keyring).unwrap()
    }

    fn headers(raw: &[u8]) -> &str {
        let text = std::str::from_utf8(raw).unwrap();
        text.split_once("\r\n\r\n").unwrap().0
    }

    #[test]
    fn each_copy_opens_for_its_recipients_only_and_the_sent_one_for_the_sender() {
        let (ada, bob, carol) = (
            key("ada@example.org"),
            key("bob@example.org"),
            key("carol@example.org"),
        );
        let keys = Keys::new(&Keyring {
            secret: vec![ada.armored.clone()],
            public: vec![public(&bob), public(&carol)],
        });
        let sent = outgoing(&draft(&["bob@example.org"], &["carol@example.org"]), &keys).unwrap();
        let [to_bob, to_carol] = sent.deliveries.as_slice() else {
            panic!("two copies");
        };
        assert_eq!(to_bob.recipients, ["bob@example.org"]);
        assert_eq!(to_carol.recipients, ["carol@example.org"]);

        let opened = read(&to_bob.raw, &bob, &ada);
        assert_eq!(opened.encryption, Encryption::Decrypted);
        assert_eq!(
            opened.text.as_deref().map(str::trim_end),
            Some("See you Friday")
        );
        assert_eq!(opened.attachments.len(), 1);
        assert_eq!(
            opened.signature.map(|check| check.status),
            Some(SignatureStatus::Valid)
        );
        assert_eq!(
            read(&to_bob.raw, &carol, &ada).encryption,
            Encryption::Undecryptable
        );
        assert_eq!(
            read(&to_carol.raw, &carol, &ada).encryption,
            Encryption::Decrypted
        );
        assert_eq!(
            read(&to_carol.raw, &bob, &ada).encryption,
            Encryption::Undecryptable
        );
        assert_eq!(
            read(&sent.sent, &ada, &ada).encryption,
            Encryption::Decrypted
        );

        // The subject stays readable; the Bcc list only on the sender's copy.
        assert!(headers(&to_bob.raw).contains("Subject: Plans"));
        assert!(!headers(&to_bob.raw).contains("carol"));
        assert!(!headers(&to_carol.raw).contains("Bcc"));
        assert!(headers(&sent.sent).contains("Bcc: <carol@example.org>"));
        for raw in [&to_bob.raw, &to_carol.raw, &sent.sent] {
            assert!(
                !raw.windows(2)
                    .any(|pair| pair[1] == b'\n' && pair[0] != b'\r')
            );
            assert!(raw.is_ascii());
        }
    }

    #[test]
    fn a_recipient_without_a_key_stops_it_before_anything_goes_out() {
        let keys = Keys::new(&Keyring {
            secret: vec![key("ada@example.org").armored],
            public: Vec::new(),
        });
        let refused = outgoing(&draft(&["bob@example.org"], &[]), &keys)
            .err()
            .unwrap();
        assert!(refused.to_string().contains("bob@example.org"));
    }

    #[test]
    fn a_note_to_yourself_is_encrypted_with_your_own_key() {
        let ada = key("ada@example.org");
        let keys = Keys::new(&Keyring {
            secret: vec![ada.armored.clone()],
            public: Vec::new(),
        });
        let sent = outgoing(&draft(&["Ada@example.org"], &[]), &keys).unwrap();
        let [to_ada] = sent.deliveries.as_slice() else {
            panic!("one copy");
        };
        assert_eq!(
            read(&to_ada.raw, &ada, &ada).encryption,
            Encryption::Decrypted
        );
    }

    #[test]
    fn an_encrypted_draft_opens_with_the_senders_key_alone() {
        let (ada, bob) = (key("ada@example.org"), key("bob@example.org"));
        let raw = build(
            &draft(&["bob@example.org"], &[]),
            &Keys::new(&Keyring {
                secret: vec![ada.armored.clone()],
                public: vec![public(&bob)],
            }),
        )
        .unwrap();
        assert_eq!(read(&raw, &ada, &ada).encryption, Encryption::Decrypted);
        assert_eq!(read(&raw, &bob, &ada).encryption, Encryption::Undecryptable);
    }

    #[test]
    fn a_message_queued_before_encryption_existed_still_reads_as_unencrypted() {
        let queued = r#"{"from":{"name":null,"email":"ada@example.org"},"to":[],"cc":[],"bcc":[],
            "subject":"s","text":"t","html":null,"in_reply_to":null,"references":[]}"#;
        let draft: Draft = serde_json::from_str(queued).unwrap();
        assert!(!draft.encrypt);
    }
}
