mod common;

use mailbowox_core::{
    AutocryptSeen, Keyring, PreferEncrypt, pgp_generate_key, read_public_keys, send_message,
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
