//! Modified UTF-7 (RFC 3501 §5.1.3), how IMAP writes mailbox names outside
//! printable ASCII.

use base64::{
    Engine,
    alphabet::IMAP_MUTF7,
    engine::{GeneralPurpose, general_purpose::NO_PAD},
};

const BASE64: GeneralPurpose = GeneralPurpose::new(&IMAP_MUTF7, NO_PAD);

pub(crate) fn encode(text: &str) -> String {
    let mut out = String::new();
    let mut wide = Vec::new();
    for c in text.chars() {
        if c == ' ' || c.is_ascii_graphic() {
            shift_out(&mut out, &mut wide);
            out.push(c);
            if c == '&' {
                out.push('-');
            }
        } else {
            wide.extend(
                c.encode_utf16(&mut [0; 2])
                    .iter()
                    .flat_map(|unit| unit.to_be_bytes()),
            );
        }
    }
    shift_out(&mut out, &mut wide);
    out
}

fn shift_out(out: &mut String, wide: &mut Vec<u8>) {
    if wide.is_empty() {
        return;
    }
    out.push('&');
    out.push_str(&BASE64.encode(&wide));
    out.push('-');
    wide.clear();
}

/// A name that isn't valid modified UTF-7 comes back as the server sent it.
pub(crate) fn decode(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some((plain, shifted)) = rest.split_once('&') {
        out.push_str(plain);
        let Some((encoded, after)) = shifted.split_once('-') else {
            return name.to_owned();
        };
        if encoded.is_empty() {
            out.push('&');
        } else {
            let Some(text) = decode_wide(encoded) else {
                return name.to_owned();
            };
            out.push_str(&text);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

fn decode_wide(encoded: &str) -> Option<String> {
    let bytes = BASE64.decode(encoded).ok()?;
    let (units, []) = bytes.as_chunks::<2>() else {
        return None;
    };
    char::decode_utf16(units.iter().map(|unit| u16::from_be_bytes(*unit)))
        .collect::<Result<_, _>>()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    #[test]
    fn matches_the_rfc_example_and_round_trips_accents() {
        assert_eq!(
            encode("~peter/mail/台北/日本語"),
            "~peter/mail/&U,BTFw-/&ZeVnLIqe-"
        );
        assert_eq!(
            decode("~peter/mail/&U,BTFw-/&ZeVnLIqe-"),
            "~peter/mail/台北/日本語"
        );
        assert_eq!(encode("Reçus & envoyés"), "Re&AOc-us &- envoy&AOk-s");
        assert_eq!(decode(&encode("Reçus & envoyés 📬")), "Reçus & envoyés 📬");
    }

    #[test]
    fn leaves_a_name_it_cannot_decode_as_it_came() {
        assert_eq!(decode("AT&T"), "AT&T");
        assert_eq!(decode("a&@@@-b"), "a&@@@-b");
    }
}
