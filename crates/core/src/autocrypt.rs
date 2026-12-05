//! Autocrypt Level 1 (<https://docs.autocrypt.org/level1.html>): the header
//! that announces the account's OpenPGP key, and what others' headers say.

use base64::{Engine, engine::general_purpose::STANDARD};

use crate::{
    pgp,
    types::{Gossip, PreferEncrypt},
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

#[cfg(test)]
mod tests {
    use crate::{compose::tests::key, pgp, types::Keyring};

    use super::{PreferEncrypt, gossip, header};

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
}
