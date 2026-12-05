use mail_builder::{
    MessageBuilder,
    headers::{address::Address as MimeAddress, content_type::ContentType, date::Date, raw::Raw},
    mime::{BodyPart, MimePart},
};

use crate::{
    autocrypt,
    error::CoreError,
    pgp, smime,
    types::{Address, Draft, Keyring, PreferEncrypt},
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

/// When a draft saved to be sent later is due, readable without its keys.
pub(crate) const SEND_AT: &str = "X-Mailbowox-Send-At";

/// The message as one copy, the Bcc list included: a draft, or plain mail to
/// send. An encrypted one opens with the sender's keys only.
pub(crate) fn build(
    draft: &Draft,
    keyring: &Keyring,
    send_at: Option<i64>,
) -> Result<Vec<u8>, CoreError> {
    let message_id = message_id(&draft.from.email)?;
    let autocrypt = autocrypt_header(draft, keyring);
    let headers = || {
        let builder = headers(draft, &message_id, true, autocrypt.as_deref());
        match send_at {
            Some(at) => builder.header(SEND_AT, Date::new(at)),
            None => builder,
        }
    };
    if !draft.encrypt {
        return write(with_body(headers(), draft));
    }
    let sealed =
        Method::choose(keyring, &[])?.seal(&content(draft, "")?, &draft.from.email, &[])?;
    write(headers().body(sealed))
}

/// What sending `draft` hands the server. Encrypted, To and Cc share one copy,
/// and each Bcc recipient gets one encrypted to their keys and the sender's: a
/// copy names the keys it was encrypted to, which would show the Bcc list.
pub(crate) fn outgoing(draft: &Draft, keyring: &Keyring) -> Result<Outgoing, CoreError> {
    let emails = |addresses: &[&Address]| addresses.iter().map(|a| a.email.clone()).collect();
    let shown: Vec<&Address> = draft.to.iter().chain(&draft.cc).collect();
    let hidden: Vec<&Address> = draft.bcc.iter().collect();
    if !draft.encrypt {
        let raw = build(draft, keyring, None)?;
        let all: Vec<&Address> = shown.iter().chain(&hidden).copied().collect();
        return Ok(Outgoing {
            deliveries: vec![Delivery {
                raw: raw.clone(),
                recipients: emails(&all),
            }],
            sent: raw,
        });
    }
    let message_id = message_id(&draft.from.email)?;
    let autocrypt = autocrypt_header(draft, keyring);
    let headers = |with_bcc| headers(draft, &message_id, with_bcc, autocrypt.as_deref());
    let shown_emails: Vec<&str> = shown.iter().map(|a| a.email.as_str()).collect();
    let all_emails: Vec<&str> = shown
        .iter()
        .chain(&hidden)
        .map(|a| a.email.as_str())
        .collect();
    let method = Method::choose(keyring, &all_emails)?;
    let content = content(draft, &gossip(&method, draft, &shown_emails))?;
    let sealed = method.seal(&content, &draft.from.email, &shown_emails)?;
    let mut deliveries = Vec::new();
    if !shown.is_empty() {
        deliveries.push(Delivery {
            raw: write(headers(false).body(sealed.clone()))?,
            recipients: emails(&shown),
        });
    }
    for address in &hidden {
        let copy = method.seal(&content, &draft.from.email, &[address.email.as_str()])?;
        deliveries.push(Delivery {
            raw: write(headers(false).body(copy))?,
            recipients: vec![address.email.clone()],
        });
    }
    Ok(Outgoing {
        sent: write(headers(true).body(sealed))?,
        deliveries,
    })
}

/// How a message is encrypted: with OpenPGP when the sender has a key and
/// every recipient one, else with S/MIME when certificates cover them all.
enum Method {
    OpenPgp(pgp::Keys),
    Smime(smime::Keys),
}

impl Method {
    /// Each method the sender has keys for, OpenPGP first, with the addresses
    /// it can't encrypt to.
    fn candidates<'a>(keyring: &Keyring, addresses: &[&'a str]) -> Vec<(Self, Vec<&'a str>)> {
        let pgp = pgp::Keys::new(keyring);
        let smime = smime::Keys::new(keyring);
        let mut found = Vec::new();
        if pgp.has_own() {
            let lacking = addresses
                .iter()
                .copied()
                .filter(|address| pgp.recipients([*address]).is_err())
                .collect();
            found.push((Self::OpenPgp(pgp), lacking));
        }
        if smime.has_own() {
            let lacking = addresses
                .iter()
                .copied()
                .filter(|address| smime.recipients([*address]).is_err())
                .collect();
            found.push((Self::Smime(smime), lacking));
        }
        found
    }

    fn choose(keyring: &Keyring, addresses: &[&str]) -> Result<Self, CoreError> {
        let mut candidates = Self::candidates(keyring, addresses);
        if let Some(index) = candidates
            .iter()
            .position(|(_, lacking)| lacking.is_empty())
        {
            return Ok(candidates.swap_remove(index).0);
        }
        Err(candidates.first().map_or_else(no_own_key, |(_, lacking)| {
            CoreError::invalid(format!("no key or certificate for {}", lacking.join(", ")))
        }))
    }

    /// `content` signed by the sender and encrypted to `addresses` and to the
    /// sender.
    fn seal(
        &self,
        content: &[u8],
        from: &str,
        addresses: &[&str],
    ) -> Result<MimePart<'static>, CoreError> {
        let addresses = addresses.iter().copied();
        Ok(match self {
            Self::OpenPgp(keys) => pgp_mime(pgp::encrypt(
                content.to_vec(),
                &keys.recipients(addresses)?,
                keys,
            )?),
            Self::Smime(keys) => {
                let recipients = keys.recipients(addresses)?;
                let enveloped = smime::sign(content, keys, from)
                    .and_then(|signed| smime::encrypt(&signed, &recipients, keys))
                    .map_err(CoreError::protocol)?;
                MimePart::new(
                    ContentType::new("application/pkcs7-mime")
                        .attribute("smime-type", "enveloped-data")
                        .attribute("name", "smime.p7m"),
                    BodyPart::Binary(enveloped.into()),
                )
                .attachment("smime.p7m")
            }
        })
    }
}

fn no_own_key() -> CoreError {
    CoreError::invalid("the sender has no OpenPGP key or S/MIME certificate")
}

/// The recipients encrypted mail can't go to yet, as `outgoing` would choose:
/// none when a method covers them all, else those the first method lacks.
pub(crate) fn lacking(keyring: &Keyring, addresses: &[&str]) -> Result<Vec<String>, CoreError> {
    let candidates = Method::candidates(keyring, addresses);
    candidates
        .iter()
        .find(|(_, lacking)| lacking.is_empty())
        .or_else(|| candidates.first())
        .map(|(_, lacking)| lacking.iter().map(|&address| address.to_owned()).collect())
        .ok_or_else(no_own_key)
}

pub(crate) fn message_id(from: &str) -> Result<String, CoreError> {
    let domain = from
        .rsplit_once('@')
        .map(|(_, domain)| domain)
        .ok_or_else(|| CoreError::invalid("the sender address has no domain"))?;
    // A random id, so the device's host name never leaks into headers.
    Ok(format!("{}@{domain}", uuid::Uuid::new_v4()))
}

/// The `Autocrypt` header the draft asks for, when the sender's OpenPGP key
/// can take encrypted mail.
fn autocrypt_header(draft: &Draft, keyring: &Keyring) -> Option<String> {
    let prefer = draft.autocrypt?;
    let key = pgp::Keys::new(keyring).autocrypt_key(&draft.from.email)?;
    autocrypt::header(&draft.from.email, prefer, &key)
}

/// `Autocrypt-Gossip` headers for the encrypted payload, folded: the key
/// each recipient shown is encrypted to, so they can write to each other
/// encrypted. OpenPGP only, and none to a single recipient.
fn gossip(method: &Method, draft: &Draft, shown: &[&str]) -> String {
    let Method::OpenPgp(keys) = method else {
        return String::new();
    };
    if draft.autocrypt.is_none() || shown.len() < 2 {
        return String::new();
    }
    shown
        .iter()
        .filter_map(|address| {
            let key = keys.gossip_key(address)?;
            let value = autocrypt::header(address, PreferEncrypt::NoPreference, &key)?;
            Some(format!(
                "Autocrypt-Gossip: {}\r\n",
                value.replace(' ', "\r\n ")
            ))
        })
        .collect()
}

fn headers<'x>(
    draft: &'x Draft,
    message_id: &str,
    with_bcc: bool,
    autocrypt: Option<&str>,
) -> MessageBuilder<'x> {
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
    if let Some(value) = autocrypt {
        builder = builder.header("Autocrypt", Raw::new(value.to_owned()));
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

/// The body as a MIME entity of its own, what gets encrypted, with
/// `headers` at its root.
fn content(draft: &Draft, headers: &str) -> Result<Vec<u8>, CoreError> {
    let mut entity = headers.as_bytes().to_vec();
    with_body(MessageBuilder::new(), draft)
        .write_body(&mut entity)
        .map_err(CoreError::protocol)?;
    Ok(entity)
}

/// RFC 3156 `multipart/encrypted`, the armored message as its second part.
fn pgp_mime(armored: String) -> MimePart<'static> {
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
                BodyPart::Binary(armored.into_bytes().into()),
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
pub(crate) mod tests {
    use super::{build, lacking, outgoing};
    use crate::{
        body::message_body,
        pgp::{generate, read_public},
        smime::read_certificates,
        types::{
            Address, Draft, Encryption, Key, Keyring, MessageBody, OutgoingAttachment,
            PreferEncrypt, SignatureStatus,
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
            autocrypt: None,
            attachments: vec![OutgoingAttachment {
                filename: "map.pdf".to_owned(),
                mime_type: "application/pdf".to_owned(),
                data: b"%PDF".to_vec(),
            }],
        }
    }

    pub(crate) fn key(email: &str) -> Key {
        generate(&format!("<{email}>")).unwrap()
    }

    pub(crate) fn public(key: &Key) -> String {
        read_public(key.armored.as_bytes())
            .unwrap()
            .remove(0)
            .armored
    }

    /// What `secret` makes of `raw`, checking signatures with `signer`'s key.
    fn read(raw: &[u8], secret: &Key, signer: &Key) -> MessageBody {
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
        let keys = Keyring {
            secret: vec![ada.armored.clone()],
            public: vec![public(&bob), public(&carol)],
        };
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
        let keys = Keyring {
            secret: vec![key("ada@example.org").armored],
            public: Vec::new(),
        };
        let refused = outgoing(&draft(&["bob@example.org"], &[]), &keys)
            .err()
            .unwrap();
        assert!(refused.to_string().contains("bob@example.org"));
    }

    #[test]
    fn a_note_to_yourself_is_encrypted_with_your_own_key() {
        let ada = key("ada@example.org");
        let keys = Keyring {
            secret: vec![ada.armored.clone()],
            public: Vec::new(),
        };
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
            &Keyring {
                secret: vec![ada.armored.clone()],
                public: vec![public(&bob)],
            },
            None,
        )
        .unwrap();
        assert_eq!(read(&raw, &ada, &ada).encryption, Encryption::Decrypted);
        assert_eq!(read(&raw, &bob, &ada).encryption, Encryption::Undecryptable);
    }

    const ADA: &str = include_str!("../testdata/smime/ada-identity.pem");
    const ADA_CERTIFICATE: &str = include_str!("../testdata/smime/ada.pem");
    const BOB: &str = include_str!("../testdata/smime/bob.pem");
    const CAROL: &str = include_str!("../testdata/smime/carol.pem");

    fn certificate(identity: &str) -> String {
        read_certificates(identity.as_bytes())
            .unwrap()
            .remove(0)
            .armored
    }

    #[test]
    fn mail_goes_out_with_openpgp_when_everyone_has_a_key_else_with_smime() {
        let (ada, bob) = (key("ada@example.org"), key("bob@example.org"));
        let mut keyring = Keyring {
            secret: vec![ada.armored, ADA.to_owned()],
            public: vec![public(&bob), certificate(BOB)],
        };
        let to_bob = draft(&["bob@example.org"], &[]);
        let sent = outgoing(&to_bob, &keyring).unwrap();
        assert!(headers(&sent.sent).contains("multipart/encrypted"));

        // Carol, in Bcc, has a certificate only: S/MIME covers everyone.
        keyring.public.push(certificate(CAROL));
        let sent = outgoing(
            &draft(&["bob@example.org"], &["carol@example.org"]),
            &keyring,
        )
        .unwrap();
        let [to_bob, to_carol] = sent.deliveries.as_slice() else {
            panic!("two copies");
        };
        assert!(headers(&to_bob.raw).contains("application/pkcs7-mime"));
        assert!(to_bob.raw.is_ascii());
        let reads = |identity: &str, raw: &[u8]| {
            let keyring = Keyring {
                secret: vec![identity.to_owned()],
                public: vec![ADA_CERTIFICATE.to_owned()],
            };
            message_body(1, raw, false, &keyring).unwrap()
        };
        let opened = reads(BOB, &to_bob.raw);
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
            reads(CAROL, &to_bob.raw).encryption,
            Encryption::Undecryptable
        );
        assert_eq!(
            reads(CAROL, &to_carol.raw).encryption,
            Encryption::Decrypted
        );
        assert_eq!(
            reads(BOB, &to_carol.raw).encryption,
            Encryption::Undecryptable
        );
        assert_eq!(reads(ADA, &sent.sent).encryption, Encryption::Decrypted);

        // Neither covers Dan: OpenPGP, tried first, says what it lacks.
        let to_dan = draft(
            &["bob@example.org", "dan@example.org"],
            &["carol@example.org"],
        );
        let refused = outgoing(&to_dan, &keyring).err().unwrap();
        assert!(
            refused
                .to_string()
                .ends_with("dan@example.org, carol@example.org")
        );
        let addresses = ["bob@example.org", "carol@example.org", "dan@example.org"];
        assert_eq!(
            lacking(&keyring, &addresses).unwrap(),
            ["carol@example.org", "dan@example.org"]
        );
        assert_eq!(
            lacking(&keyring, &addresses[..2]).unwrap(),
            Vec::<String>::new()
        );
        lacking(&Keyring::default(), &addresses).unwrap_err();
    }

    #[test]
    fn a_draft_is_sealed_with_smime_when_the_sender_has_only_a_certificate() {
        let keyring = Keyring {
            secret: vec![ADA.to_owned()],
            public: Vec::new(),
        };
        let raw = build(&draft(&["bob@example.org"], &[]), &keyring, None).unwrap();
        assert!(headers(&raw).contains("application/pkcs7-mime"));
        assert_eq!(
            message_body(1, &raw, false, &keyring).unwrap().encryption,
            Encryption::Decrypted
        );
    }

    #[test]
    fn a_saved_draft_opens_back_as_it_was_given_plain_or_sealed() {
        let ada = key("ada@example.org");
        let mut given = draft(&["bob@example.org"], &["carol@example.org"]);
        given.cc = vec![Address {
            name: Some("Dan".to_owned()),
            email: "dan@example.org".to_owned(),
        }];
        given.html = Some("<p>See you <b>Friday</b></p>".to_owned());
        given.in_reply_to = Some("first@example.org".to_owned());
        given.references = vec!["first@example.org".to_owned()];
        for (encrypt, secret) in [
            (false, String::new()),
            (true, ada.armored),
            (true, ADA.to_owned()),
        ] {
            let given = Draft {
                encrypt,
                ..given.clone()
            };
            let keyring = Keyring {
                secret: vec![secret],
                public: Vec::new(),
            };
            let raw = build(&given, &keyring, Some(1_800_000_000)).unwrap();
            assert_eq!(crate::body::draft(&raw, &keyring).unwrap(), given);
        }
    }

    #[test]
    fn mail_announces_the_senders_key_in_a_header_that_reads_back() {
        let ada = key("ada@example.org");
        let keyring = Keyring {
            secret: vec![ada.armored.clone()],
            public: Vec::new(),
        };
        let mut plain = draft(&["bob@example.org"], &[]);
        plain.encrypt = false;
        assert!(!headers(&build(&plain, &keyring, None).unwrap()).contains("Autocrypt"));

        plain.autocrypt = Some(PreferEncrypt::Mutual);
        let raw = build(&plain, &keyring, None).unwrap();
        assert!(
            raw.split(|&byte| byte == b'\n')
                .all(|line| line.len() <= 79)
        );
        let message = mail_parser::MessageParser::new().parse(&raw).unwrap();
        let values = message
            .root()
            .headers()
            .all("Autocrypt")
            .filter_map(|header| header.value().as_text());
        let (armored, prefer) = crate::autocrypt::read(values, "ada@example.org").unwrap();
        assert_eq!(prefer, PreferEncrypt::Mutual);
        assert_eq!(
            read_public(armored.as_bytes()).unwrap()[0].fingerprint,
            ada.fingerprint
        );
    }

    #[test]
    fn encrypted_mail_tells_each_recipient_shown_the_others_keys_inside_only() {
        let [ada, bob, carol, dan] =
            ["ada", "bob", "carol", "dan"].map(|name| key(&format!("{name}@example.org")));
        let keyring = Keyring {
            secret: vec![ada.armored.clone()],
            public: vec![public(&bob), public(&carol), public(&dan)],
        };
        let mut mail = draft(
            &["bob@example.org", "carol@example.org"],
            &["dan@example.org"],
        );
        let gossiped = |raw: &[u8], reader: &Key| {
            read(raw, reader, &ada)
                .gossip
                .into_iter()
                .map(|gossip| {
                    (
                        gossip.address,
                        read_public(gossip.armored.as_bytes()).unwrap()[0]
                            .fingerprint
                            .clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        let sent = outgoing(&mail, &keyring).unwrap();
        assert_eq!(gossiped(&sent.deliveries[0].raw, &bob), []);

        mail.autocrypt = Some(PreferEncrypt::NoPreference);
        let sent = outgoing(&mail, &keyring).unwrap();
        let [shown, to_dan] = sent.deliveries.as_slice() else {
            panic!("two copies");
        };
        let expected = vec![
            ("bob@example.org".to_owned(), bob.fingerprint.clone()),
            ("carol@example.org".to_owned(), carol.fingerprint),
        ];
        assert_eq!(gossiped(&shown.raw, &bob), expected);
        assert_eq!(gossiped(&to_dan.raw, &dan), expected);
        assert!(!String::from_utf8_lossy(&shown.raw).contains("Autocrypt-Gossip"));

        mail.to.pop();
        let sent = outgoing(&mail, &keyring).unwrap();
        assert_eq!(gossiped(&sent.deliveries[0].raw, &bob), []);
    }

    #[test]
    fn a_message_queued_before_encryption_existed_still_reads_as_unencrypted() {
        let queued = r#"{"from":{"name":null,"email":"ada@example.org"},"to":[],"cc":[],"bcc":[],
            "subject":"s","text":"t","html":null,"in_reply_to":null,"references":[]}"#;
        let draft: Draft = serde_json::from_str(queued).unwrap();
        assert!(!draft.encrypt);
    }
}
