//! Autocrypt Level 1 (<https://docs.autocrypt.org/level1.html>): the header
//! that announces the account's OpenPGP key, what others' headers say, and
//! the Setup Message that carries the key to another device.

use std::collections::BTreeMap;

use base64::{Engine, engine::general_purpose::STANDARD};
use mail_builder::{MessageBuilder, headers::raw::Raw, mime::MimePart};
use mail_parser::AddressList;
use rand::{Rng, rngs::OsRng};

use crate::{
    body, compose,
    error::CoreError,
    pgp,
    types::{Gossip, Keyring, PreferEncrypt, SetupImport},
};

/// Larger headers are invalid, to send or to read.
const MAX_HEADER: usize = 10 * 1024;

/// The `Autocrypt` header value announcing `key`, binary, for `address`.
/// `None` when it would be too large.
pub(crate) fn header(address: &str, prefer: PreferEncrypt, key: &[u8]) -> Option<String> {
    // Readers drop the spaces, which let the header fold.
    let keydata = STANDARD
        .encode(key)
        .as_bytes()
        .chunks(64)
        .map(String::from_utf8_lossy)
        .collect::<Vec<_>>()
        .join(" ");
    let prefer = match prefer {
        PreferEncrypt::Mutual => "prefer-encrypt=mutual; ",
        PreferEncrypt::NoPreference => "",
    };
    let value = format!("addr={address}; {prefer}keydata={keydata}");
    (value.len() <= MAX_HEADER).then_some(value)
}

/// The key, armored, and the preference that a message from `from` announces
/// in `values`, its `Autocrypt` headers: none unless exactly one is valid.
pub(crate) fn read<'v>(
    values: impl IntoIterator<Item = &'v str>,
    from: &str,
) -> Option<(String, PreferEncrypt)> {
    let mut valid = values
        .into_iter()
        .filter_map(parse)
        .filter(|(addr, ..)| addr.eq_ignore_ascii_case(from));
    let (_, key, prefer) = valid.next()?;
    valid.next().is_none().then_some((key, prefer))
}

/// The keys `values`, the `Autocrypt-Gossip` headers of an encrypted
/// payload, give for `recipients`, the message's `To`, `Cc` and `Reply-To`,
/// lower-case. Headers naming anyone else are ignored.
pub(crate) fn gossip<'v>(
    values: impl IntoIterator<Item = &'v str>,
    recipients: &[String],
) -> Vec<Gossip> {
    values
        .into_iter()
        .filter_map(parse)
        .filter_map(|(addr, armored, _)| {
            let address = addr.to_lowercase();
            recipients
                .contains(&address)
                .then_some(Gossip { address, armored })
        })
        .collect()
}

/// The address, the key armored and the preference of a header that ends
/// with its key and has no attribute it doesn't know but those marked
/// optional with an underscore.
fn parse(value: &str) -> Option<(&str, String, PreferEncrypt)> {
    if value.len() > MAX_HEADER {
        return None;
    }
    let (mut addr, mut prefer, mut keydata) = (None, PreferEncrypt::NoPreference, None);
    for attribute in value.split(';').filter(|a| !a.trim().is_empty()) {
        if keydata.is_some() {
            return None;
        }
        let (name, content) = attribute.split_once('=')?;
        match name.trim() {
            "addr" => addr = Some(content.trim()),
            "prefer-encrypt" if content.trim() == "mutual" => prefer = PreferEncrypt::Mutual,
            "prefer-encrypt" => {}
            "keydata" => keydata = Some(content),
            name if name.starts_with('_') => {}
            _ => return None,
        }
    }
    let keydata: String = keydata?
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let key = pgp::read_autocrypt(&STANDARD.decode(keydata).ok()?)?;
    Some((addr?, key, prefer))
}

const SETUP_TEXT: &str = "This message carries your Autocrypt settings and your secret key \
from the device that sent it.\r\n\r\nTo set up another device, choose to import an Autocrypt Setup \
Message there and enter the Setup Code the sending device showed.\r\n\r\nYou can keep this message as a \
backup of your secret key, with the Setup Code written down somewhere safe.\r\n";

/// An Autocrypt Setup Message from and to `address` carrying the key the
/// account announces, with the Setup Code that opens it: 36 random digits,
/// for the screen only.
pub(crate) fn setup_message(
    keyring: &Keyring,
    address: &str,
    prefer: PreferEncrypt,
) -> Result<(String, Vec<u8>), CoreError> {
    let digits: Vec<char> = (0..36)
        .map(|_| char::from(b'0' + OsRng.gen_range(0..10)))
        .collect();
    let code = dashed(&digits);
    let header = |name: &str, value: &str| (name.to_owned(), vec![value.to_owned()]);
    let prefer = match prefer {
        PreferEncrypt::Mutual => "mutual",
        PreferEncrypt::NoPreference => "nopreference",
    };
    let key = pgp::Keys::new(keyring).armored_secret(&BTreeMap::from([header(
        "Autocrypt-Prefer-Encrypt",
        prefer,
    )]))?;
    let begin: String = digits.iter().take(2).collect();
    let armored = pgp::encrypt_to_code(
        key.into_bytes(),
        &code,
        &BTreeMap::from([
            header("Passphrase-Format", "numeric9x4"),
            header("Passphrase-Begin", &begin),
        ]),
    )?;
    // Plain ASCII in short lines, sent as it is so other apps find the armor.
    let attachment = format!(
        "<html><body><p>\nThis is the Autocrypt Setup file used to transfer your secret key\n\
         to another device. The Setup Code shown on the sending device opens it.\n\
         </p><pre>\n{armored}</pre></body></html>\n"
    )
    .replace('\n', "\r\n");
    let raw = MessageBuilder::new()
        .message_id(compose::message_id(address)?)
        .from(address)
        .to(address)
        .subject("Autocrypt Setup Message")
        .header("Autocrypt-Setup-Message", Raw::new("v1"))
        .body(MimePart::new(
            "multipart/mixed",
            vec![
                MimePart::new("text/plain", SETUP_TEXT),
                MimePart::new("application/autocrypt-setup", attachment)
                    .attachment("autocrypt-setup-message.html")
                    .transfer_encoding("7bit"),
            ],
        ))
        .write_to_vec()
        .map_err(CoreError::protocol)?;
    Ok((code, raw))
}

/// The encrypted key of `raw`, armored, when it is an Autocrypt Setup
/// Message `address` sent itself.
pub(crate) fn setup_payload(raw: &[u8], address: &str) -> Option<String> {
    let message = body::parse(raw).ok()?;
    let root = message.root();
    let headers = root.headers();
    let own = |list: Option<AddressList<'_>>| {
        let mut addresses = list.into_iter().flat_map(|list| list.mailboxes());
        addresses
            .next()
            .and_then(|mailbox| mailbox.address())
            .is_some_and(|found| found.eq_ignore_ascii_case(address))
            && addresses.next().is_none()
    };
    let version = headers.get("Autocrypt-Setup-Message")?.value().as_text()?;
    if version.trim() != "v1" || !own(headers.from()) || !own(headers.to()) {
        return None;
    }
    let part = root.root_part().children().find(|part| {
        body::media_type(part)
            .is_some_and(|(ctype, subtype)| ctype == "application" && subtype == "autocrypt-setup")
    })?;
    let text = String::from_utf8(part.decoded().into_owned()).ok()?;
    let (begin, end) = ("-----BEGIN PGP MESSAGE-----", "-----END PGP MESSAGE-----");
    let (_, rest) = text.split_once(begin)?;
    let (inside, _) = rest.split_once(end)?;
    Some(format!("{begin}{inside}{end}"))
}

/// The value of the armor header `name` of `armored`, which starts with its
/// `BEGIN` line.
pub(crate) fn armor_header<'a>(armored: &'a str, name: &str) -> Option<&'a str> {
    armored
        .lines()
        .skip(1)
        .take_while(|line| !line.trim().is_empty())
        .find_map(|line| {
            let (header, value) = line.split_once(':')?;
            (header.trim() == name).then(|| value.trim())
        })
}

/// The keys an Autocrypt Setup Message `address` sent itself carries, and the
/// preference it gives, opened with `code` as typed: 36 digits grouped any
/// way stand for the dashed numeric code. `Auth` when the code doesn't open
/// it.
pub(crate) fn import_setup_message(
    raw: &[u8],
    address: &str,
    code: &str,
) -> Result<SetupImport, CoreError> {
    let armored = setup_payload(raw, address)
        .ok_or_else(|| CoreError::invalid("not an Autocrypt Setup Message of this account"))?;
    let digits: Vec<char> = code.chars().filter(char::is_ascii_digit).collect();
    let numeric = digits.len() == 36
        && code
            .chars()
            .all(|c| c.is_ascii_digit() || c == '-' || c.is_whitespace());
    let code = if numeric {
        dashed(&digits)
    } else {
        code.to_owned()
    };
    let content = pgp::decrypt_with_code(&armored, &code)?;
    let content = String::from_utf8_lossy(&content);
    let end = "-----END PGP PRIVATE KEY BLOCK-----";
    let (inside, _) = content
        .split_once(end)
        .ok_or_else(|| CoreError::invalid("the Setup Message holds no secret key"))?;
    let key = format!("{}{end}", inside.trim_start());
    let prefer = if armor_header(&key, "Autocrypt-Prefer-Encrypt") == Some("mutual") {
        PreferEncrypt::Mutual
    } else {
        PreferEncrypt::NoPreference
    };
    Ok(SetupImport {
        keys: pgp::import_secret(key.as_bytes(), "")?,
        prefer,
    })
}

/// Nine blocks of four digits, as the Setup Code is shown and used.
fn dashed(digits: &[char]) -> String {
    digits
        .chunks(4)
        .map(|block| block.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(test)]
mod tests {
    use crate::{
        compose::tests::key,
        error::CoreError,
        pgp,
        types::{Key, Keyring},
    };

    use super::{
        PreferEncrypt, armor_header, gossip, header, import_setup_message, setup_message,
        setup_payload,
    };

    /// The example of the Autocrypt Level 1 specification (CC0), with the key
    /// it carries and the code that opens it.
    const EXAMPLE: &[u8] = include_bytes!("../testdata/autocrypt/setup-message.eml");
    const EXAMPLE_KEY: &str = include_str!("../testdata/autocrypt/setup-message-key.asc");
    const EXAMPLE_CODE: &str = "1742-0185-6197-1303-7016-8412-3581-4441-0597";
    const ALICE: &str = "alice@autocrypt.example";

    fn fingerprints(keys: &[Key]) -> Vec<&str> {
        keys.iter().map(|key| key.fingerprint.as_str()).collect()
    }

    #[test]
    fn gossip_about_anyone_but_the_recipients_is_ignored() {
        let bob = key("bob@example.org");
        let keyring = Keyring {
            secret: vec![bob.armored],
            public: Vec::new(),
        };
        let keydata = pgp::Keys::new(&keyring)
            .autocrypt_key("bob@example.org")
            .unwrap();
        let value = header("Bob@example.org", PreferEncrypt::NoPreference, &keydata).unwrap();
        let to = |address: &str| vec![address.to_owned()];
        let learned = gossip([value.as_str()], &to("bob@example.org"));
        assert_eq!(learned[0].address, "bob@example.org");
        assert_eq!(gossip([value.as_str()], &to("carol@example.org")), []);
    }

    #[test]
    fn the_specifications_setup_message_opens_with_its_code_typed_any_way() {
        let carried = pgp::read_public(EXAMPLE_KEY.as_bytes()).unwrap();
        for typed in [
            EXAMPLE_CODE,
            &EXAMPLE_CODE.replace('-', " "),
            &EXAMPLE_CODE.replace('-', ""),
        ] {
            let imported = import_setup_message(EXAMPLE, ALICE, typed).unwrap();
            assert_eq!(fingerprints(&imported.keys), fingerprints(&carried));
            assert_eq!(imported.prefer, PreferEncrypt::Mutual);
        }
        let armored = setup_payload(EXAMPLE, ALICE).unwrap();
        assert_eq!(armor_header(&armored, "Passphrase-Begin"), Some("17"));
        assert_eq!(
            armor_header(&armored, "Passphrase-Format"),
            Some("numeric9x4")
        );

        let wrong = EXAMPLE_CODE.replace("0597", "0598");
        assert!(matches!(
            import_setup_message(EXAMPLE, ALICE, &wrong),
            Err(CoreError::Auth { .. })
        ));
        assert!(matches!(
            import_setup_message(EXAMPLE, ALICE, "1742"),
            Err(CoreError::Auth { .. })
        ));
        // Someone else's, or one sent to someone else, is not the account's.
        assert!(setup_payload(EXAMPLE, "bob@autocrypt.example").is_none());
    }

    #[test]
    fn a_setup_message_carries_the_announced_key_to_the_code_shown_only() {
        let ada = key("ada@example.org");
        let keyring = Keyring {
            secret: vec![ada.armored.clone()],
            public: Vec::new(),
        };
        let (code, raw) =
            setup_message(&keyring, "ada@example.org", PreferEncrypt::NoPreference).unwrap();
        let blocks: Vec<&str> = code.split('-').collect();
        assert_eq!(blocks.len(), 9);
        assert!(
            blocks
                .iter()
                .all(|block| block.len() == 4 && block.bytes().all(|b| b.is_ascii_digit()))
        );
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains(&code) && !text.contains(&code.replace('-', "")));
        assert!(text.contains("Autocrypt-Setup-Message: v1"));

        let armored = setup_payload(&raw, "ada@example.org").unwrap();
        assert_eq!(armor_header(&armored, "Passphrase-Begin"), code.get(..2));
        let imported = import_setup_message(&raw, "Ada@example.org", &code).unwrap();
        assert_eq!(fingerprints(&imported.keys), [ada.fingerprint.as_str()]);
        assert_eq!(imported.prefer, PreferEncrypt::NoPreference);
    }
}
