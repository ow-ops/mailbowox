mod common;

use mailbowox_core::{
    Address, AttachmentInfo, CoreError, Encryption, Flags, Keyring, OutgoingAttachment,
    SignatureStatus, build_message, pgp_generate_key, pgp_import_secret_keys, pgp_read_public_keys,
    send_message,
};

#[tokio::test]
async fn fetch_body_sanitises_html_and_lists_attachments() {
    let Some(()) = common::local_server() else {
        return;
    };
    let subject = common::unique("newsletter");
    let mut draft = common::draft("bob", "alice", &subject, "plain version");
    draft.html = Some(
        r#"<p onclick="x()">Hello</p><script>alert(1)</script><img src="https://tracker.test/p.gif">"#
            .into(),
    );
    draft.attachments.push(OutgoingAttachment {
        filename: "notes.txt".into(),
        mime_type: "text/plain".into(),
        data: b"attached bytes".to_vec(),
    });
    draft.attachments.push(OutgoingAttachment {
        filename: "other.txt".into(),
        mime_type: "text/plain".into(),
        data: b"another bytes!".to_vec(),
    });
    let raw = build_message(draft, Keyring::default()).expect("build");

    let alice = common::connect("alice").await;
    let uid = alice
        .append("INBOX".into(), raw, Flags::default())
        .await
        .expect("append")
        .expect("UIDPLUS");
    let uid_validity = common::uid_validity(&alice, "INBOX").await;

    let body = alice
        .fetch_body("INBOX".into(), uid_validity, uid, false, Keyring::default())
        .await
        .expect("body");
    let html = body.html.expect("an html part");
    assert!(html.contains("Hello"));
    assert!(!html.contains("<script"));
    assert!(!html.contains("onclick"));
    assert!(!html.contains("tracker.test"));
    assert!(body.has_remote_content);
    assert_eq!(body.blocked_remote, 1);
    assert_eq!(body.text.as_deref().map(str::trim), Some("plain version"));

    let attachment = body
        .attachments
        .iter()
        .find(|a| a.filename.as_deref() == Some("notes.txt"))
        .expect("the attachment");
    assert_eq!(attachment.mime_type, "text/plain");
    // The message is mixed(alternative(text, html), notes, other).
    assert_eq!(attachment.section.as_deref(), Some("2"));
    let bytes = alice
        .fetch_attachment(
            "INBOX".into(),
            uid_validity,
            uid,
            attachment.clone(),
            Vec::new(),
        )
        .await
        .expect("attachment");
    assert_eq!(bytes, b"attached bytes");

    // Only that part is downloaded: with an index that names another part, the section still finds it.
    let by_section = AttachmentInfo {
        index: 0,
        ..attachment.clone()
    };
    let bytes = alice
        .fetch_attachment("INBOX".into(), uid_validity, uid, by_section, Vec::new())
        .await
        .expect("attachment by its section");
    assert_eq!(bytes, b"attached bytes");

    // A section that holds another part, here one of the same size and type, is not taken for it.
    let misplaced = AttachmentInfo {
        section: Some("3".into()),
        ..attachment.clone()
    };
    let bytes = alice
        .fetch_attachment("INBOX".into(), uid_validity, uid, misplaced, Vec::new())
        .await
        .expect("attachment from the whole message");
    assert_eq!(bytes, b"attached bytes");

    let summary = common::wait_for_subject(&alice, "INBOX", &subject).await;
    assert!(summary.flags.seen, "fetching the body marks it seen");
    assert!(summary.has_attachments);

    let allowed = alice
        .fetch_body("INBOX".into(), uid_validity, uid, true, Keyring::default())
        .await
        .expect("body");
    assert!(
        allowed
            .html
            .expect("html")
            .contains("https://tracker.test/p.gif")
    );
}

#[tokio::test]
async fn fetching_a_missing_uid_is_not_found() {
    let Some(()) = common::local_server() else {
        return;
    };
    let alice = common::connect("alice").await;
    let uid_validity = common::uid_validity(&alice, "INBOX").await;
    let err = alice
        .fetch_body(
            "INBOX".into(),
            uid_validity,
            u32::MAX - 1,
            false,
            Keyring::default(),
        )
        .await
        .expect_err("no such message");
    assert!(matches!(err, CoreError::NotFound { .. }), "{err:?}");
}

#[tokio::test]
async fn mail_encrypted_by_gnupg_opens_from_the_server_with_its_attachment() {
    let Some(()) = common::local_server() else {
        return;
    };
    let secret: Vec<String> = pgp_import_secret_keys(
        include_bytes!("../testdata/pgp/bob.sec.asc").to_vec(),
        "bob passphrase".into(),
    )
    .expect("Bob's key")
    .into_iter()
    .map(|key| key.armored)
    .collect();
    let public = pgp_read_public_keys(include_bytes!("../testdata/pgp/alice.pub.asc").to_vec())
        .expect("Alice's key")
        .into_iter()
        .map(|key| key.armored)
        .collect();

    let bob = common::connect("bob").await;
    let raw = include_bytes!("../testdata/pgp/encrypted-signed.eml").to_vec();
    let uid = bob
        .append("INBOX".into(), raw, Flags::default())
        .await
        .expect("append")
        .expect("UIDPLUS");
    let uid_validity = common::uid_validity(&bob, "INBOX").await;
    let keyring = Keyring {
        secret: secret.clone(),
        public,
    };
    let body = bob
        .fetch_body("INBOX".into(), uid_validity, uid, false, keyring)
        .await
        .expect("body");
    assert_eq!(body.encryption, Encryption::Decrypted);
    assert_eq!(
        body.signature.map(|check| check.status),
        Some(SignatureStatus::Valid)
    );
    let [pdf] = body.attachments.as_slice() else {
        panic!("one attachment: {:?}", body.attachments);
    };
    let bytes = bob
        .fetch_attachment("INBOX".into(), uid_validity, uid, pdf.clone(), secret)
        .await
        .expect("the attachment");
    assert_eq!(bytes, b"PDF");
}

#[tokio::test]
async fn mail_sent_encrypted_opens_for_its_recipient_and_is_signed_by_its_sender() {
    let Some(()) = common::local_server() else {
        return;
    };
    let key = |name: &str| {
        pgp_generate_key(name.into(), format!("{name}@mailbowox.test")).expect("a key")
    };
    let public = |secret: &str| {
        pgp_read_public_keys(secret.as_bytes().to_vec())
            .expect("its public half")
            .into_iter()
            .map(|key| key.armored)
            .collect::<Vec<_>>()
    };
    let (alice, bob) = (key("alice"), key("bob"));
    let subject = common::unique("encrypted");
    let mut draft = common::draft("alice", "bob", &subject, "Count me in.");
    draft.encrypt = true;
    let sent = send_message(
        common::account("alice"),
        draft,
        Keyring {
            secret: vec![alice.armored.clone()],
            public: public(&bob.armored),
        },
    )
    .await
    .expect("sent");
    assert!(!String::from_utf8_lossy(&sent).contains("Count me in."));

    let session = common::connect("bob").await;
    let summary = common::wait_for_subject(&session, "INBOX", &subject).await;
    let uid_validity = common::uid_validity(&session, "INBOX").await;
    let body = session
        .fetch_body(
            "INBOX".into(),
            uid_validity,
            summary.uid,
            false,
            Keyring {
                secret: vec![bob.armored],
                public: public(&alice.armored),
            },
        )
        .await
        .expect("body");
    assert_eq!(body.encryption, Encryption::Decrypted);
    assert_eq!(
        body.text.as_deref().map(str::trim_end),
        Some("Count me in.")
    );
    assert_eq!(
        body.signature.map(|check| check.status),
        Some(SignatureStatus::Valid)
    );
}

#[tokio::test]
async fn a_bcc_copy_refused_after_the_others_went_out_is_unconfirmed() {
    let Some(()) = common::local_server() else {
        return;
    };
    let key = |email: &str| pgp_generate_key(String::new(), email.into()).expect("a key");
    let public = |secret: &str| {
        pgp_read_public_keys(secret.as_bytes().to_vec())
            .expect("its public half")
            .into_iter()
            .map(|key| key.armored)
            .collect::<Vec<_>>()
    };
    let (alice, bob, nobody) = (
        key("alice@mailbowox.test"),
        key("bob@mailbowox.test"),
        key("nobody@mailbowox.test"),
    );
    let subject = common::unique("bcc refused");
    let mut draft = common::draft("alice", "bob", &subject, "x");
    draft.bcc = vec![Address {
        name: None,
        email: "nobody@mailbowox.test".into(),
    }];
    draft.encrypt = true;
    let sent = send_message(
        common::account("alice"),
        draft,
        Keyring {
            secret: vec![alice.armored],
            public: [public(&bob.armored), public(&nobody.armored)].concat(),
        },
    )
    .await;
    let Err(CoreError::Unconfirmed { message }) = sent else {
        panic!("unconfirmed: {sent:?}");
    };
    assert!(message.starts_with("not sent to nobody@mailbowox.test:"));
    let session = common::connect("bob").await;
    common::wait_for_subject(&session, "INBOX", &subject).await;
}
