#![expect(
    clippy::expect_used,
    reason = "test failures should stop the test at the failed assertion"
)]

mod common;

use std::{sync::Arc, time::Duration};

use mailbowox_core::{Claim, Draft, Flags, Keyring, MailSession, MailboxRole, build_message};

const SEND_AT: i64 = 1_900_000_000;

async fn drafts(session: &MailSession) -> String {
    session
        .list_mailboxes()
        .await
        .expect("list")
        .into_iter()
        .find(|m| m.role == Some(MailboxRole::Drafts))
        .map_or_else(|| "Drafts".to_owned(), |m| m.name)
}

/// A draft to send later, saved in `mailbox`, and its UID.
async fn schedule(session: &MailSession, mailbox: &str) -> (Draft, u32) {
    let draft = common::draft("alice", "bob", &common::unique("later"), "x");
    let raw = build_message(draft.clone(), Keyring::default(), Some(SEND_AT)).expect("build");
    let flags = Flags {
        draft: true,
        seen: true,
        ..Flags::default()
    };
    let uid = session
        .append(mailbox.to_owned(), raw, flags)
        .await
        .expect("append")
        .expect("UIDPLUS");
    (draft, uid)
}

async fn claim(
    session: &Arc<MailSession>,
    at: (&str, u32, u32),
    keyword: &str,
    take_over: bool,
) -> Claim {
    let (mailbox, uid_validity, uid) = at;
    session
        .claim_draft(
            mailbox.to_owned(),
            uid_validity,
            uid,
            keyword.to_owned(),
            take_over,
        )
        .await
        .expect("claim")
}

async fn take(session: &Arc<MailSession>, at: (&str, u32, u32), keyword: &str) -> Claim {
    let (mailbox, uid_validity, uid) = at;
    session
        .take_draft(mailbox.to_owned(), uid_validity, uid, keyword.to_owned())
        .await
        .expect("take")
}

#[tokio::test]
async fn two_devices_claiming_at_once_never_both_hold_the_draft() {
    let Some(()) = common::local_server() else {
        return;
    };
    let (one, two) = (
        common::connect("alice").await,
        common::connect("alice").await,
    );
    let mailbox = drafts(&one).await;
    assert!(
        one.can_schedule(mailbox.clone())
            .await
            .expect("can schedule")
    );
    let uid_validity = common::uid_validity(&one, &mailbox).await;

    for _ in 0..5 {
        let (_, uid) = schedule(&one, &mailbox).await;
        let at = (mailbox.as_str(), uid_validity, uid);
        let synced = one
            .sync(mailbox.clone(), None, Vec::new(), 1)
            .await
            .expect("sync");
        assert_eq!(
            synced
                .changed
                .iter()
                .find(|m| m.uid == uid)
                .and_then(|m| m.send_at),
            Some(SEND_AT)
        );

        // Both stepping back is allowed; both holding it is not. They try again until one holds it.
        let holder = loop {
            let (first, second) = tokio::join!(
                claim(&one, at, "$mbxsend-one", false),
                claim(&two, at, "$mbxsend-two", false)
            );
            assert_ne!((first, second), (Claim::Held, Claim::Held));
            match (first, second) {
                (Claim::Held, _) => break (&one, &two, "$mbxsend-one", "$mbxsend-two"),
                (_, Claim::Held) => break (&two, &one, "$mbxsend-two", "$mbxsend-one"),
                _ => tokio::time::sleep(Duration::from_millis(300)).await,
            }
        };
        let (holder, other, own, others) = holder;
        assert_eq!(claim(other, at, others, false).await, Claim::Taken);
        assert_eq!(take(other, at, others).await, Claim::Taken);
        assert_eq!(take(holder, at, own).await, Claim::Held);
        assert_eq!(take(other, at, others).await, Claim::Gone);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[tokio::test]
async fn taking_a_draft_over_leaves_its_first_claimant_without_it() {
    let Some(()) = common::local_server() else {
        return;
    };
    let (owner, user) = (
        common::connect("alice").await,
        common::connect("alice").await,
    );
    let mailbox = drafts(&owner).await;
    let uid_validity = common::uid_validity(&owner, &mailbox).await;
    let (_, uid) = schedule(&owner, &mailbox).await;
    let at = (mailbox.as_str(), uid_validity, uid);

    assert_eq!(
        claim(&owner, at, "$mbxsend-owner", false).await,
        Claim::Held
    );
    assert_eq!(claim(&user, at, "$mbxsend-user", false).await, Claim::Taken);
    assert_eq!(claim(&user, at, "$mbxsend-user", true).await, Claim::Held);

    assert_eq!(take(&owner, at, "$mbxsend-owner").await, Claim::Taken);
    assert_eq!(take(&user, at, "$mbxsend-user").await, Claim::Held);
    assert_eq!(claim(&owner, at, "$mbxsend-owner", true).await, Claim::Gone);
}

#[tokio::test]
async fn a_released_draft_can_be_claimed_by_another_device() {
    let Some(()) = common::local_server() else {
        return;
    };
    let (one, two) = (
        common::connect("alice").await,
        common::connect("alice").await,
    );
    let mailbox = drafts(&one).await;
    let uid_validity = common::uid_validity(&one, &mailbox).await;
    let (draft, uid) = schedule(&one, &mailbox).await;
    let at = (mailbox.as_str(), uid_validity, uid);
    let opened = two
        .open_draft(mailbox.clone(), uid_validity, uid, Keyring::default())
        .await
        .expect("open");
    assert_eq!(opened.subject, draft.subject);
    assert_eq!(opened.to, draft.to);

    assert_eq!(claim(&one, at, "$mbxsend-one", false).await, Claim::Held);
    one.release_draft(
        mailbox.clone(),
        uid_validity,
        uid,
        "$mbxsend-one".to_owned(),
    )
    .await
    .expect("release");
    assert_eq!(claim(&two, at, "$mbxsend-two", false).await, Claim::Held);
    assert_eq!(take(&two, at, "$mbxsend-two").await, Claim::Held);
}

#[tokio::test]
async fn a_take_over_racing_the_owners_last_step_leaves_one_sender() {
    let Some(()) = common::local_server() else {
        return;
    };
    let (owner, user) = (
        common::connect("alice").await,
        common::connect("alice").await,
    );
    let mailbox = drafts(&owner).await;
    let uid_validity = common::uid_validity(&owner, &mailbox).await;
    for _ in 0..5 {
        let (_, uid) = schedule(&owner, &mailbox).await;
        let at = (mailbox.as_str(), uid_validity, uid);
        assert_eq!(
            claim(&owner, at, "$mbxsend-owner", false).await,
            Claim::Held
        );

        let (owner_took, user_claimed) = tokio::join!(
            take(&owner, at, "$mbxsend-owner"),
            claim(&user, at, "$mbxsend-user", true)
        );
        let user_took = if user_claimed == Claim::Held {
            take(&user, at, "$mbxsend-user").await
        } else {
            user_claimed
        };
        let senders = [owner_took, user_took]
            .iter()
            .filter(|&&took| took == Claim::Held)
            .count();
        assert!(senders <= 1, "{owner_took:?} and {user_took:?}");
        // Whoever did not send leaves the draft for the next attempt, never a second copy.
        if senders == 0 {
            assert_eq!(claim(&user, at, "$mbxsend-user", true).await, Claim::Held);
            assert_eq!(take(&user, at, "$mbxsend-user").await, Claim::Held);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
