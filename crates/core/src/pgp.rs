//! OpenPGP (RFC 9580): the account's keys, and the mail they open and the
//! signatures they check.

use std::io::Cursor;

use pgp::{
    armor::Headers,
    composed::{
        ArmorOptions, CleartextSignedMessage, DecryptionOptions, Deserializable, DetachedSignature,
        EncryptionCaps, KeyType, Message, MessageBuilder, PublicOrSecret, SecretKeyParamsBuilder,
        SignedKeyDetails, SignedPublicKey, SignedPublicSubKey, SignedSecretKey, SignedSecretSubKey,
        SubkeyParamsBuilder, TheRing,
    },
    crypto::{
        ecc_curve::ECCCurve, hash::HashAlgorithm, public_key::PublicKeyAlgorithm,
        sym::SymmetricKeyAlgorithm,
    },
    packet::{KeyFlags, PublicSubkey, SecretSubkey, Signature},
    ser::Serialize,
    types::{KeyDetails, Password, SignedUser, SigningKey, StringToKey, Timestamp, VerifyingKey},
};
use rand::rngs::OsRng;

use crate::{
    error::CoreError,
    types::{Key, Keyring, SignatureCheck, SignatureStatus},
};

/// A `Keyring` read. Keys that don't parse are left out: each was read when
/// it was imported.
pub(crate) struct Keys {
    secret: Vec<SignedSecretKey>,
    /// The public halves of `secret`.
    own: Vec<SignedPublicKey>,
    public: Vec<SignedPublicKey>,
}

impl Keys {
    pub(crate) fn new(keyring: &Keyring) -> Self {
        let secret: Vec<SignedSecretKey> = keyring
            .secret
            .iter()
            .filter_map(|armored| SignedSecretKey::from_string(armored).ok())
            .map(|(key, _)| key)
            .collect();
        Self {
            own: secret.iter().map(SignedSecretKey::to_public_key).collect(),
            secret,
            public: keyring
                .public
                .iter()
                .filter_map(|armored| SignedPublicKey::from_string(armored).ok())
                .map(|(key, _)| key)
                .collect(),
        }
    }

    pub(crate) const fn has_own(&self) -> bool {
        !self.secret.is_empty()
    }

    /// The account's key as its `Autocrypt` header sends it.
    pub(crate) fn autocrypt_key(&self, address: &str) -> Option<Vec<u8>> {
        minimal(self.own.first()?, address)
    }

    /// The first key `recipients` encrypts to for `address`, as an
    /// `Autocrypt-Gossip` header sends it.
    pub(crate) fn gossip_key(&self, address: &str) -> Option<Vec<u8>> {
        let address = address.to_lowercase();
        let key = self
            .known()
            .find(|key| emails(key).any(|named| named == address))?;
        minimal(key, &address)
    }

    /// The secret key `autocrypt_key` announces, whole, armored with
    /// `headers`.
    pub(crate) fn armored_secret(&self, headers: &Headers) -> Result<String, CoreError> {
        self.secret
            .first()
            .ok_or_else(|| CoreError::invalid("the account has no OpenPGP key"))?
            .to_armored_string(ArmorOptions {
                headers: Some(headers),
                include_checksum: true,
            })
            .map_err(CoreError::protocol)
    }

    /// Others' keys, then the account's own, which sign what it sent and
    /// open what it sends itself.
    fn known(&self) -> impl Iterator<Item = &SignedPublicKey> {
        self.public.iter().chain(&self.own)
    }

    /// Every saved key of each address: whichever the recipient still holds
    /// opens the message.
    pub(crate) fn recipients<'e>(
        &self,
        addresses: impl IntoIterator<Item = &'e str>,
    ) -> Result<Vec<&SignedPublicKey>, CoreError> {
        let mut found = Vec::new();
        for address in addresses {
            let address = address.to_lowercase();
            let before = found.len();
            found.extend(
                self.known()
                    .filter(|key| emails(key).any(|named| named == address)),
            );
            if found.len() == before {
                return Err(CoreError::invalid(format!("no OpenPGP key for {address}")));
            }
        }
        Ok(found)
    }
}

/// `key` as Autocrypt sends it, binary: the primary key, the user ID naming
/// `address` (else the first) and a subkey that takes encrypted mail, each
/// with its newest signature. `None` without such a subkey. Autocrypt carries
/// one subkey: a classical one when there is, which every client reads.
fn minimal(key: &SignedPublicKey, address: &str) -> Option<Vec<u8>> {
    let address = address.to_lowercase();
    let users = &key.details.users;
    let user = users
        .iter()
        .find(|user| user.id.as_str().and_then(email).as_ref() == Some(&address))
        .or_else(|| users.first())?;
    let subkey = mail_subkeys(key)
        .find(|subkey| !is_post_quantum(subkey))
        .or_else(|| mail_subkeys(key).next())?;
    let newest = |signatures: &[Signature]| {
        signatures
            .iter()
            .max_by_key(|sig| sig.created())
            .cloned()
            .into_iter()
            .collect()
    };
    SignedPublicKey {
        primary_key: key.primary_key.clone(),
        details: SignedKeyDetails::new(
            Vec::new(),
            Vec::new(),
            vec![SignedUser {
                id: user.id.clone(),
                signatures: newest(&user.signatures),
            }],
            Vec::new(),
        ),
        public_subkeys: vec![SignedPublicSubKey {
            key: subkey.key.clone(),
            signatures: newest(&subkey.signatures),
        }],
    }
    .to_bytes()
    .ok()
}

/// A new key for `user_id` (`Name <address>`): Ed25519 to certify and sign,
/// X25519 and ML-KEM-768+X25519 to encrypt to. Version 4, which every OpenPGP
/// program reads; the X25519 subkey is for those without ML-KEM. AES-256
/// listed, as RFC 9980 asks of keys with ML-KEM.
pub(crate) fn generate(user_id: &str) -> Result<Key, CoreError> {
    let encryption = |key_type| {
        SubkeyParamsBuilder::default()
            .key_type(key_type)
            .can_encrypt(EncryptionCaps::All)
            .build()
            .map_err(CoreError::protocol)
    };
    let key = SecretKeyParamsBuilder::default()
        .key_type(KeyType::Ed25519Legacy)
        .can_certify(true)
        .can_sign(true)
        .primary_user_id(user_id.into())
        .preferred_symmetric_algorithms(vec![SymmetricKeyAlgorithm::AES256].into())
        .subkeys(vec![
            encryption(KeyType::ECDH(ECCCurve::Curve25519Legacy))?,
            encryption(KeyType::MlKem768X25519)?,
        ])
        .build()
        .map_err(CoreError::protocol)?
        .generate(OsRng)
        .map_err(CoreError::protocol)?;
    secret_key(&key)
}

/// The secret key `armored` with an ML-KEM-768+X25519 subkey to encrypt to,
/// which RFC 9980 allows on version 4 keys too; as it was when it has one.
/// Its fingerprint stays.
pub(crate) fn add_post_quantum(armored: &str) -> Result<Key, CoreError> {
    let (mut key, _) = SignedSecretKey::from_string(armored).map_err(CoreError::invalid)?;
    if mail_subkeys(&key.to_public_key()).any(is_post_quantum) {
        return secret_key(&key);
    }
    let (public_params, secret_params) = KeyType::MlKem768X25519
        .generate(OsRng)
        .map_err(CoreError::protocol)?;
    let subkey = SecretSubkey::new(
        PublicSubkey::new(
            key.primary_key.version(),
            PublicKeyAlgorithm::MlKem768X25519,
            Timestamp::now(),
            None,
            public_params,
        )
        .map_err(CoreError::protocol)?,
        secret_params,
    )
    .map_err(CoreError::protocol)?;
    let mut flags = KeyFlags::default();
    flags.set_encrypt_comms(true);
    flags.set_encrypt_storage(true);
    let binding = subkey
        .sign(
            OsRng,
            &key.primary_key,
            key.primary_key.public_key(),
            &Password::empty(),
            flags,
            None,
        )
        .map_err(CoreError::protocol)?;
    key.secret_subkeys
        .push(SignedSecretSubKey::new(subkey, vec![binding]));
    secret_key(&key)
}

/// The secret keys in `data`, armored or binary, without the passphrase that
/// protected them: the secret store keeps them from then on. `Auth` when a
/// key is protected and `passphrase` doesn't open it.
pub(crate) fn import_secret(data: &[u8], passphrase: &str) -> Result<Vec<Key>, CoreError> {
    let password = Password::from(passphrase);
    let locked = |_| CoreError::Auth {
        message: "the passphrase does not open the key".to_owned(),
    };
    let mut keys = Vec::new();
    for key in read(data)? {
        let PublicOrSecret::Secret(mut key) = key else {
            continue;
        };
        key.primary_key.remove_password(&password).map_err(locked)?;
        for subkey in &mut key.secret_subkeys {
            subkey.key.remove_password(&password).map_err(locked)?;
        }
        keys.push(secret_key(&key)?);
    }
    if keys.is_empty() {
        return Err(CoreError::invalid("no secret key found"));
    }
    Ok(keys)
}

/// The public keys in `data`, armored or binary; a secret key gives its public half.
pub(crate) fn read_public(data: &[u8]) -> Result<Vec<Key>, CoreError> {
    let keys: Vec<Key> = read(data)?
        .into_iter()
        .map(|key| match key {
            PublicOrSecret::Public(key) => public_key(&key),
            PublicOrSecret::Secret(key) => public_key(&key.to_public_key()),
        })
        .collect::<Result<_, _>>()?;
    if keys.is_empty() {
        return Err(CoreError::invalid("no key found"));
    }
    Ok(keys)
}

/// Keys whose self-signatures hold; others are dropped.
fn read(data: &[u8]) -> Result<Vec<PublicOrSecret>, CoreError> {
    let (keys, _) = PublicOrSecret::from_reader_many(Cursor::new(data))
        .map_err(|err| CoreError::invalid(format!("not an OpenPGP key: {err}")))?;
    Ok(keys
        .filter_map(Result::ok)
        .filter(|key| key.verify_bindings().is_ok())
        .collect())
}

fn secret_key(key: &SignedSecretKey) -> Result<Key, CoreError> {
    let public = key.to_public_key();
    Ok(Key {
        armored: key
            .to_armored_string(ArmorOptions::default())
            .map_err(CoreError::protocol)?,
        ..public_key(&public)?
    })
}

fn public_key(key: &SignedPublicKey) -> Result<Key, CoreError> {
    let user_ids: Vec<String> = key
        .details
        .users
        .iter()
        .filter_map(|user| user.id.as_str().map(str::to_owned))
        .collect();
    Ok(Key {
        armored: key
            .to_armored_string(ArmorOptions::default())
            .map_err(CoreError::protocol)?,
        fingerprint: format!("{:X}", key.fingerprint()),
        emails: emails(key).collect(),
        user_ids,
        created_at: i64::from(key.created_at().as_secs()),
        post_quantum: mail_subkeys(key).any(is_post_quantum),
    })
}

/// The address a user ID names: `Name <address>`, or a bare address.
fn email(user_id: &str) -> Option<String> {
    let address = match user_id.rsplit_once('<') {
        Some((_, rest)) => rest.split_once('>')?.0,
        None => user_id,
    }
    .trim();
    address.contains('@').then(|| address.to_lowercase())
}

/// The plaintext of an OpenPGP message encrypted to one of the account's
/// keys, and the check of a signature it carries. `None` when none of them
/// opens it or it fails its integrity check: no plaintext comes out before
/// the whole of it passed.
pub(crate) fn decrypt(
    data: &[u8],
    keys: &Keys,
    sender: &str,
) -> Option<(Vec<u8>, Option<SignatureCheck>)> {
    let (message, _) = Message::from_reader(Cursor::new(data)).ok()?;
    let password = Password::empty();
    let ring = TheRing {
        secret_keys: keys.secret.iter().collect(),
        key_passwords: vec![&password; keys.secret.len()],
        // GnuPG 2.4 and later write this to keys it made itself; it is
        // authenticated like the standard formats.
        decrypt_options: DecryptionOptions::new().enable_gnupg_aead(),
        ..TheRing::default()
    };
    let (mut message, _) = message.decrypt_the_ring(ring, true).ok()?;
    if message.is_compressed() {
        message = message.decompress().ok()?;
    }
    let plaintext = message.as_data_vec().ok()?;
    let signature = match &message {
        Message::Signed { reader, .. } => {
            Some(check(reader.signature(0).ok()?, keys, sender, |key| {
                message.verify(key.dyn_key()).is_ok()
            }))
        }
        _ => None,
    };
    Some((plaintext, signature))
}

/// `content` signed by the account's key and encrypted to `recipients` and to
/// the account's own keys, so its Sent copy opens too. Armored, with the CRLF
/// line ends mail needs. SEIPD v1, which every OpenPGP program reads.
pub(crate) fn encrypt(
    content: Vec<u8>,
    recipients: &[&SignedPublicKey],
    keys: &Keys,
) -> Result<String, CoreError> {
    let signer = keys
        .secret
        .first()
        .ok_or_else(|| CoreError::invalid("the sender has no OpenPGP key"))?;
    // A key named twice, such as the sender's when they wrote to themselves, is encrypted to once.
    let mut to: Vec<&SignedPublicKey> = Vec::new();
    for key in recipients.iter().copied().chain(&keys.own) {
        if !to
            .iter()
            .any(|known| known.fingerprint() == key.fingerprint())
        {
            to.push(key);
        }
    }
    let mut builder =
        MessageBuilder::from_bytes("", content).seipd_v1(OsRng, SymmetricKeyAlgorithm::AES256);
    for key in to {
        let mut parts = encryption_parts(key).peekable();
        if parts.peek().is_none() {
            return Err(CoreError::invalid(format!(
                "the key {:X} can't be encrypted to",
                key.fingerprint()
            )));
        }
        for part in parts {
            match part {
                Component::Primary(key) => builder.encrypt_to_key(OsRng, key),
                Component::Subkey(key) => builder.encrypt_to_key(OsRng, key),
            }
            .map_err(CoreError::protocol)?;
        }
    }
    builder.sign(
        signing_part(signer),
        Password::empty(),
        HashAlgorithm::Sha256,
    );
    let armored = builder
        .to_armored_string(OsRng, ArmorOptions::default())
        .map_err(CoreError::protocol)?;
    Ok(armored.replace('\n', "\r\n"))
}

/// `content` encrypted to `code` alone, armored with `headers`: AES-256,
/// its key derived from the code by iterated and salted SHA-256.
pub(crate) fn encrypt_to_code(
    content: Vec<u8>,
    code: &str,
    headers: &Headers,
) -> Result<String, CoreError> {
    let mut builder =
        MessageBuilder::from_bytes("", content).seipd_v1(OsRng, SymmetricKeyAlgorithm::AES256);
    builder
        .encrypt_with_password(StringToKey::new_default(OsRng), &Password::from(code))
        .map_err(CoreError::protocol)?;
    builder
        .to_armored_string(
            OsRng,
            ArmorOptions {
                headers: Some(headers),
                include_checksum: true,
            },
        )
        .map_err(CoreError::protocol)
}

/// What `armored`, encrypted to `code`, holds. `Auth` when the code doesn't
/// open it: a wrong code only shows when the integrity check fails.
pub(crate) fn decrypt_with_code(armored: &str, code: &str) -> Result<Vec<u8>, CoreError> {
    let wrong = || CoreError::Auth {
        message: "the code does not open it".to_owned(),
    };
    let (message, _) = Message::from_string(armored).map_err(CoreError::invalid)?;
    let mut message = message
        .decrypt_with_password(&Password::from(code))
        .map_err(|_| wrong())?;
    if message.is_compressed() {
        message = message.decompress().map_err(|_| wrong())?;
    }
    message.as_data_vec().map_err(|_| wrong())
}

/// A key from an `Autocrypt` header, armored: one whose bindings hold and
/// that takes encrypted mail.
pub(crate) fn read_autocrypt(data: &[u8]) -> Option<String> {
    let key = SignedPublicKey::from_bytes(data).ok()?;
    if key.verify_bindings().is_err() || encryption_parts(&key).next().is_none() {
        return None;
    }
    key.to_armored_string(ArmorOptions::default()).ok()
}

fn takes_mail(flags: &KeyFlags) -> bool {
    flags.encrypt_comms() || flags.encrypt_storage()
}

fn mail_subkeys(key: &SignedPublicKey) -> impl Iterator<Item = &SignedPublicSubKey> {
    key.public_subkeys.iter().filter(|subkey| {
        subkey
            .signatures
            .iter()
            .any(|sig| takes_mail(&sig.key_flags()))
    })
}

fn is_post_quantum(subkey: &SignedPublicSubKey) -> bool {
    matches!(
        subkey.key.algorithm(),
        PublicKeyAlgorithm::MlKem768X25519 | PublicKeyAlgorithm::MlKem1024X448
    )
}

/// The subkeys flagged to take encrypted mail, else the primary key when it
/// is. Only the ML-KEM subkeys when there are: a classical one next to them
/// would let a quantum computer open the message (RFC 9980, section 8.1).
fn encryption_parts(key: &SignedPublicKey) -> impl Iterator<Item = Component<'_>> {
    let post_quantum = mail_subkeys(key).any(is_post_quantum);
    let subkeys: Vec<Component<'_>> = mail_subkeys(key)
        .filter(|subkey| !post_quantum || is_post_quantum(subkey))
        .map(Component::Subkey)
        .collect();
    let primary = subkeys.is_empty()
        && key
            .details
            .users
            .iter()
            .flat_map(|user| &user.signatures)
            .any(|sig| takes_mail(&sig.key_flags()));
    subkeys
        .into_iter()
        .chain(primary.then_some(Component::Primary(key)))
}

/// A subkey flagged for signing, else the primary key, which certifies and
/// most often signs.
fn signing_part(key: &SignedSecretKey) -> &dyn SigningKey {
    let primary: &dyn SigningKey = &key.primary_key;
    key.secret_subkeys
        .iter()
        .find(|subkey| subkey.signatures.iter().any(|sig| sig.key_flags().sign()))
        .map_or(primary, |subkey| &subkey.key)
}

/// A detached signature (`application/pgp-signature`) over `content`.
pub(crate) fn verify_detached(
    content: &[u8],
    signature: &[u8],
    keys: &Keys,
    sender: &str,
) -> SignatureCheck {
    let Ok((signature, _)) = DetachedSignature::from_armor_single(Cursor::new(signature)) else {
        return SignatureCheck {
            status: SignatureStatus::Invalid,
            fingerprint: None,
            certificate: None,
        };
    };
    check(Some(&signature.signature), keys, sender, |key| {
        match key {
            Component::Primary(key) => signature.verify(key, content),
            Component::Subkey(key) => signature.verify(key, content),
        }
        .is_ok()
    })
}

/// The text of a cleartext-signed message, and the check of its signature.
pub(crate) fn verify_cleartext(
    text: &str,
    keys: &Keys,
    sender: &str,
) -> Option<(String, SignatureCheck)> {
    let (message, _) = CleartextSignedMessage::from_string(text).ok()?;
    let check = check(message.signatures().first(), keys, sender, |key| {
        match key {
            Component::Primary(key) => message.verify(key),
            Component::Subkey(key) => message.verify(key),
        }
        .is_ok()
    });
    Some((message.signed_text(), check))
}

/// A key that may have made a signature: rPGP checks each kind on its own.
#[derive(Clone, Copy)]
enum Component<'a> {
    Primary(&'a SignedPublicKey),
    Subkey(&'a SignedPublicSubKey),
}

impl<'a> Component<'a> {
    fn dyn_key(self) -> &'a dyn VerifyingKey {
        match self {
            Self::Primary(key) => key,
            Self::Subkey(key) => key,
        }
    }
}

/// Which of the keys made `signature`, by the issuer it names, and whether
/// `verify` holds for it.
fn check(
    signature: Option<&Signature>,
    keys: &Keys,
    sender: &str,
    verify: impl Fn(Component<'_>) -> bool,
) -> SignatureCheck {
    let issued_by = |key: &dyn VerifyingKey| {
        signature.is_some_and(|signature| {
            signature.issuer_fingerprint().contains(&&key.fingerprint())
                || signature.issuer_key_id().contains(&&key.legacy_key_id())
        })
    };
    for key in keys.known() {
        let components = std::iter::once(Component::Primary(key))
            .chain(key.public_subkeys.iter().map(Component::Subkey));
        for component in components {
            if !issued_by(component.dyn_key()) {
                continue;
            }
            let status = if !verify(component) {
                SignatureStatus::Invalid
            } else if emails(key).any(|email| email == sender) {
                SignatureStatus::Valid
            } else {
                SignatureStatus::OtherSigner
            };
            return SignatureCheck {
                status,
                fingerprint: Some(format!("{:X}", key.fingerprint())),
                certificate: None,
            };
        }
    }
    SignatureCheck {
        status: SignatureStatus::UnknownKey,
        fingerprint: None,
        certificate: None,
    }
}

fn emails(key: &SignedPublicKey) -> impl Iterator<Item = String> + '_ {
    key.details
        .users
        .iter()
        .filter_map(|user| user.id.as_str().and_then(email))
}

#[cfg(test)]
mod tests {
    use pgp::{
        composed::{
            ArmorOptions, Deserializable, Esk, Message, MessageBuilder, SignedPublicKey,
            SignedSecretKey,
        },
        crypto::{public_key::PublicKeyAlgorithm, sym::SymmetricKeyAlgorithm},
        types::KeyDetails,
    };
    use rand::rngs::OsRng;

    use super::{Keys, add_post_quantum, decrypt, encrypt, generate, import_secret, read_public};
    use crate::{error::CoreError, types::Keyring};

    fn keys(secret: &str) -> Keys {
        Keys::new(&Keyring {
            secret: vec![secret.to_owned()],
            public: Vec::new(),
        })
    }

    #[test]
    fn opens_the_rfc_9980_message_to_a_version_4_ml_kem_subkey() {
        let keys = keys(include_str!("../testdata/pgp/rfc9980-v4.sec.asc"));
        let (plaintext, _) = decrypt(
            include_bytes!("../testdata/pgp/rfc9980-v4-seipd1.asc"),
            &keys,
            "pqc-test-key@example.com",
        )
        .expect("opened");
        assert_eq!(plaintext, b"Testing\n");
    }

    #[test]
    fn mail_to_a_key_with_an_ml_kem_subkey_is_encrypted_to_it_alone() {
        let key = generate("<bob@example.org>").expect("a key");
        assert!(key.post_quantum);
        let keys = keys(&key.armored);
        let armored = encrypt(b"hello".to_vec(), &[], &keys).expect("encrypted");
        let (message, _) = Message::from_string(&armored).expect("a message");
        let Message::Encrypted { esk, .. } = &message else {
            panic!("not encrypted");
        };
        let [Esk::PublicKeyEncryptedSessionKey(pkesk)] = esk.as_slice() else {
            panic!("encrypted to more than the ML-KEM subkey");
        };
        assert_eq!(
            pkesk.algorithm().expect("an algorithm"),
            PublicKeyAlgorithm::MlKem768X25519
        );
        let (plaintext, _) = decrypt(armored.as_bytes(), &keys, "bob@example.org").expect("opened");
        assert_eq!(plaintext, b"hello");
    }

    #[test]
    fn mail_from_a_sender_without_ml_kem_opens_with_a_new_key() {
        let key = generate("<bob@example.org>").expect("a key");
        let public = SignedSecretKey::from_string(&key.armored)
            .expect("a key")
            .0
            .to_public_key();
        let classical = public
            .public_subkeys
            .iter()
            .find(|subkey| subkey.key.algorithm() == PublicKeyAlgorithm::ECDH)
            .expect("an X25519 subkey");
        let mut builder = MessageBuilder::from_bytes("", b"hello".to_vec())
            .seipd_v1(OsRng, SymmetricKeyAlgorithm::AES256);
        builder
            .encrypt_to_key(OsRng, &classical.key)
            .expect("encrypted");
        let armored = builder
            .to_armored_string(OsRng, ArmorOptions::default())
            .expect("armored");
        let (plaintext, _) =
            decrypt(armored.as_bytes(), &keys(&key.armored), "alice@example.org").expect("opened");
        assert_eq!(plaintext, b"hello");
    }

    #[test]
    fn an_existing_key_takes_an_ml_kem_subkey_once_and_keeps_its_fingerprint() {
        let [old] = import_secret(
            include_bytes!("../testdata/pgp/bob.sec.asc"),
            "bob passphrase",
        )
        .expect("opened")
        .try_into()
        .ok()
        .expect("one key");
        assert!(!old.post_quantum);
        let upgraded = add_post_quantum(&old.armored).expect("upgraded");
        assert!(upgraded.post_quantum);
        assert_eq!(upgraded.fingerprint, old.fingerprint);
        // Its binding holds, or reading it would leave it out.
        let [public] = read_public(upgraded.armored.as_bytes())
            .expect("a key")
            .try_into()
            .ok()
            .expect("one key");
        assert!(public.post_quantum);
        let again = add_post_quantum(&upgraded.armored).expect("unchanged");
        let subkeys = |armored: &str| {
            SignedSecretKey::from_string(armored)
                .expect("a key")
                .0
                .secret_subkeys
                .len()
        };
        assert_eq!(subkeys(&again.armored), subkeys(&upgraded.armored));
    }

    #[test]
    fn autocrypt_announces_the_classical_subkey() {
        let key = generate("<bob@example.org>").expect("a key");
        let announced = keys(&key.armored)
            .autocrypt_key("bob@example.org")
            .expect("announced");
        let announced = SignedPublicKey::from_bytes(announced.as_slice()).expect("a key");
        let [subkey] = announced.public_subkeys.as_slice() else {
            panic!("one subkey");
        };
        assert_eq!(subkey.key.algorithm(), PublicKeyAlgorithm::ECDH);
    }

    #[test]
    fn a_new_key_names_its_address_and_gives_its_public_half() {
        let key = generate("Bob <Bob@Example.org>").expect("a key");
        assert_eq!(key.emails, ["bob@example.org"]);
        assert!(key.armored.contains("PRIVATE KEY BLOCK"));
        let [public] = read_public(key.armored.as_bytes())
            .expect("a key")
            .try_into()
            .ok()
            .expect("one key");
        assert_eq!(public.fingerprint, key.fingerprint);
        assert!(public.armored.contains("PUBLIC KEY BLOCK"));
    }

    #[test]
    fn a_protected_key_needs_its_passphrase_and_is_kept_without_it() {
        let exported = include_bytes!("../testdata/pgp/bob.sec.asc");
        assert!(matches!(
            import_secret(exported, "wrong"),
            Err(CoreError::Auth { .. })
        ));
        let [key] = import_secret(exported, "bob passphrase")
            .expect("opened")
            .try_into()
            .ok()
            .expect("one key");
        assert_eq!(key.emails, ["bob@example.org"]);
        // Freed of the passphrase: it opens with none.
        import_secret(key.armored.as_bytes(), "").unwrap();
        assert!(matches!(
            import_secret(include_bytes!("../testdata/pgp/alice.pub.asc"), ""),
            Err(CoreError::Invalid { .. })
        ));
    }
}
