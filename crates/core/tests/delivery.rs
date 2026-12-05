mod common;

use mailbowox_core::{
    Address, AutocryptSeen, Keyring, PreferEncrypt, import_setup_message, pgp_generate_key,
    read_public_keys, send_message, send_setup_message,
};

#[tokio::test]
async fn mail_bob_sends_shows_up_in_alices_sync() {
    let Some(()) = common::local_server() else {
        return;
    };
    let subject = common::unique("hello alice");
    let raw = common::bob_sends_alice(&subject, "Lunch at noon? The usual place.").await;
    assert!(String::from_utf8_lossy(&raw).contains("Message-ID: <"));

    let alice = common::connect("alice").await;
    let message = common::wait_for_subject(&alice, "INBOX", &subject).await;

    assert_eq!(message.from.len(), 1);
    assert_eq!(message.from[0].email, "bob@mailbowox.test");
    assert_eq!(message.from[0].name.as_deref(), Some("bob"));
    assert_eq!(message.to[0].email, "alice@mailbowox.test");
    assert_eq!(message.preview, "Lunch at noon? The usual place.");
    assert!(message.message_id.is_some());
    assert!(!message.flags.seen);
    assert!(!message.has_attachments);
    assert!(message.size > 0);
    assert!(message.date > 1_700_000_000);
}

#[tokio::test]
async fn the_key_bobs_mail_announces_reaches_alices_sync() {
    let Some(()) = common::local_server() else {
        return;
    };
    let subject = common::unique("autocrypt");
    let key = pgp_generate_key("bob".to_owned(), "bob@mailbowox.test".to_owned()).expect("a key");
    let mut draft = common::draft("bob", "alice", &subject, "Hello");
    draft.autocrypt = Some(PreferEncrypt::Mutual);
    let keyring = Keyring {
        secret: vec![key.armored.clone()],
        public: Vec::new(),
    };
    send_message(common::account("bob"), draft, keyring)
        .await
        .expect("sent");

    let alice = common::connect("alice").await;
    let message = common::wait_for_subject(&alice, "INBOX", &subject).await;
    let AutocryptSeen::Key {
        armored, prefer, ..
    } = message.autocrypt
    else {
        panic!("no key announced: {:?}", message.autocrypt);
    };
    assert_eq!(prefer, PreferEncrypt::Mutual);
    let announced = read_public_keys(armored.into_bytes()).expect("a key");
    assert_eq!(announced[0].fingerprint, key.fingerprint);
}

#[tokio::test]
async fn encrypted_mail_to_two_gives_alice_the_key_bob_was_encrypted_to() {
    let Some(()) = common::local_server() else {
        return;
    };
    let subject = common::unique("gossip");
    let [alice_key, bob_key] = ["alice", "bob"].map(|name| {
        pgp_generate_key(name.to_owned(), format!("{name}@mailbowox.test")).expect("a key")
    });
    let mut draft = common::draft("bob", "alice", &subject, "Hello both");
    draft.cc = vec![Address {
        name: None,
        email: "bob@mailbowox.test".to_owned(),
    }];
    draft.encrypt = true;
    draft.autocrypt = Some(PreferEncrypt::NoPreference);
    let alice_public = read_public_keys(alice_key.armored.clone().into_bytes()).expect("a key");
    let keyring = Keyring {
        secret: vec![bob_key.armored.clone()],
        public: vec![alice_public[0].armored.clone()],
    };
    send_message(common::account("bob"), draft, keyring)
        .await
        .expect("sent");

    let alice = common::connect("alice").await;
    let message = common::wait_for_subject(&alice, "INBOX", &subject).await;
    let uid_validity = common::uid_validity(&alice, "INBOX").await;
    let body = alice
        .fetch_body(
            "INBOX".into(),
            uid_validity,
            message.uid,
            false,
            Keyring {
                secret: vec![alice_key.armored],
                public: Vec::new(),
            },
        )
        .await
        .expect("a body");
    let gossiped: Vec<(String, String)> = body
        .gossip
        .into_iter()
        .map(|gossip| {
            let key = read_public_keys(gossip.armored.into_bytes()).expect("a key");
            (gossip.address, key[0].fingerprint.clone())
        })
        .collect();
    assert_eq!(
        gossiped,
        [
            ("alice@mailbowox.test".to_owned(), alice_key.fingerprint),
            ("bob@mailbowox.test".to_owned(), bob_key.fingerprint),
        ]
    );
}

#[tokio::test]
async fn bobs_setup_message_reaches_his_inbox_and_opens_with_the_code_shown() {
    let Some(()) = common::local_server() else {
        return;
    };
    let key = pgp_generate_key("bob".to_owned(), "bob@mailbowox.test".to_owned()).expect("a key");
    let keyring = Keyring {
        secret: vec![key.armored.clone()],
        public: Vec::new(),
    };
    let code = send_setup_message(common::account("bob"), keyring, PreferEncrypt::Mutual)
        .await
        .expect("sent");

    let bob = common::connect("bob").await;
    // Earlier runs left theirs: the newest is this one once it arrived.
    let mut imported = None;
    for _ in 0..50 {
        if let Some(setup) = bob
            .find_setup_message("bob@mailbowox.test".to_owned())
            .await
            .expect("searched")
            && let Ok(found) =
                import_setup_message(setup.raw, "bob@mailbowox.test".to_owned(), code.clone())
        {
            imported = Some(found);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let imported = imported.expect("the code opens bob's setup message");
    assert_eq!(imported.keys[0].fingerprint, key.fingerprint);
    assert_eq!(imported.prefer, PreferEncrypt::Mutual);
}
