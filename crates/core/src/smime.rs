//! S/MIME (RFC 8551): the account's certificates, the mail they open and
//! send, and the signatures they check and make.

use std::{borrow::Cow, error::Error, sync::OnceLock, time::Duration};

use aes_gcm::{
    AesGcm, KeyInit,
    aead::{Aead, AeadCore, Payload, consts::U12, generic_array::GenericArray},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use cbc::cipher::{BlockCipher, BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use cms::{
    authenveloped_data::AuthEnvelopedData,
    cert::{
        CertificateChoices, IssuerAndSerialNumber,
        x509::{
            Certificate,
            attr::Attribute,
            ext::pkix::{KeyUsage, SubjectAltName, SubjectKeyIdentifier, name::GeneralName},
            spki::AlgorithmIdentifierOwned,
            time::Time,
        },
    },
    content_info::{CmsVersion, ContentInfo},
    enveloped_data::{
        EncryptedContentInfo, EnvelopedData, KeyTransRecipientInfo, RecipientIdentifier,
        RecipientInfo, RecipientInfos,
    },
    revocation::RevocationInfoChoices,
    signed_data::{
        CertificateSet, DigestAlgorithmIdentifiers, EncapsulatedContentInfo, SignedAttributes,
        SignedData, SignerIdentifier, SignerInfo, SignerInfos,
    },
};
use der::{
    Any, Decode, DecodeOwned, Encode, EncodeValue, EncodingRules, Sequence, Tagged,
    asn1::{ObjectIdentifier, OctetString, SetOfVec, UtcTime},
    oid::db::{
        rfc5911::{
            DES_EDE_3_CBC, ID_AES_128_CBC, ID_AES_128_GCM, ID_AES_192_CBC, ID_AES_256_CBC,
            ID_AES_256_GCM, ID_CONTENT_TYPE, ID_CT_AUTH_ENVELOPED_DATA, ID_DATA, ID_ENVELOPED_DATA,
            ID_MESSAGE_DIGEST, ID_SIGNED_DATA, ID_SIGNING_TIME,
        },
        rfc5912::{
            ID_MGF_1, ID_RSAES_OAEP, ID_SHA_1, ID_SHA_256, ID_SHA_384, ID_SHA_512, RSA_ENCRYPTION,
        },
    },
};
use rand::{RngCore, rngs::OsRng};
use rsa::{
    Oaep, Pkcs1v15Encrypt, Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey,
    pkcs1::DecodeRsaPrivateKey,
    pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey},
};
use rustls::pki_types::{
    CertificateDer, SignatureVerificationAlgorithm, TrustAnchor, UnixTime,
    pem::{PemObject, SectionKind},
};
use sha2::{Digest, Sha256, Sha384, Sha512, digest::DynDigest};
use webpki::{EndEntityCert, ring as algorithms};

use crate::{
    error::CoreError,
    types::{Key, Keyring, SignatureCheck, SignatureStatus},
};

/// id-kp-emailProtection (1.3.6.1.5.5.7.3.4), as webpki takes it: the DER
/// value, without tag and length.
const EMAIL_PROTECTION: &[u8] = &[0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x04];

/// `SignedData`, with its content read as the OCTET STRING it is: cms reads
/// it as `Any`, which keeps the chunk headers of the BER that mail clients
/// write.
#[derive(Sequence)]
struct Signed {
    version: CmsVersion,
    digest_algorithms: DigestAlgorithmIdentifiers,
    encap_content_info: Encapsulated,
    #[asn1(context_specific = "0", tag_mode = "IMPLICIT", optional = "true")]
    certificates: Option<CertificateSet>,
    #[asn1(context_specific = "1", tag_mode = "IMPLICIT", optional = "true")]
    crls: Option<RevocationInfoChoices>,
    signer_infos: SignerInfos,
}

#[derive(Sequence)]
struct Encapsulated {
    econtent_type: ObjectIdentifier,
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT", optional = "true")]
    econtent: Option<OctetString>,
}

/// RSAES-OAEP-params (RFC 4055). Absent fields are SHA-1, MGF1 with SHA-1
/// and the empty label.
#[derive(Sequence)]
struct OaepParams {
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT", optional = "true")]
    hash: Option<AlgorithmIdentifierOwned>,
    #[asn1(context_specific = "1", tag_mode = "EXPLICIT", optional = "true")]
    mask: Option<AlgorithmIdentifierOwned>,
    #[asn1(context_specific = "2", tag_mode = "EXPLICIT", optional = "true")]
    label: Option<AlgorithmIdentifierOwned>,
}

/// `GCMParameters` (RFC 5084). An absent tag length is 12.
#[derive(Sequence)]
struct GcmParams {
    nonce: OctetString,
    #[asn1(optional = "true")]
    tag_length: Option<u8>,
}

/// A `Keyring` read. Its OpenPGP keys, and anything that doesn't parse, are
/// left out: each was read when it was imported.
pub(crate) struct Keys {
    identities: Vec<Identity>,
    /// Certificates trusted as they are: those the user accepted, and the
    /// account's own.
    accepted: Vec<Certificate>,
    anchors: Cow<'static, [TrustAnchor<'static>]>,
}

struct Identity {
    key: RsaPrivateKey,
    certificate: Certificate,
    /// The authorities' certificates, which signed mail carries.
    chain: Vec<Certificate>,
}

impl Keys {
    /// Trusting the authorities Mozilla trusts for mail.
    pub(crate) fn new(keyring: &Keyring) -> Self {
        Self::trusting(keyring, Cow::Borrowed(roots()))
    }

    fn trusting(keyring: &Keyring, anchors: Cow<'static, [TrustAnchor<'static>]>) -> Self {
        let identities: Vec<Identity> = keyring
            .secret
            .iter()
            .filter_map(|text| {
                let (key, mut chain) = identity(text.as_bytes()).ok()?;
                if chain.is_empty() {
                    return None;
                }
                let certificate = chain.remove(0);
                Some(Identity {
                    key,
                    certificate,
                    chain,
                })
            })
            .collect();
        let accepted = identities
            .iter()
            .map(|identity| identity.certificate.clone())
            .chain(
                keyring
                    .public
                    .iter()
                    .flat_map(|text| certificates(text.as_bytes())),
            )
            .collect();
        Self {
            identities,
            accepted,
            anchors,
        }
    }

    pub(crate) fn has_own(&self) -> bool {
        self.signer("").is_some()
    }

    /// An identity valid now, the one naming `from` when there is.
    fn signer(&self, from: &str) -> Option<&Identity> {
        let now = now();
        let mut valid = self
            .identities
            .iter()
            .filter(|identity| valid_at(&identity.certificate, now));
        let first = valid.clone().next();
        valid
            .find(|identity| {
                emails(&identity.certificate)
                    .iter()
                    .any(|email| email.eq_ignore_ascii_case(from))
            })
            .or(first)
    }

    /// Every accepted certificate of each address that mail can be encrypted
    /// to now: whichever the recipient still holds the key of opens it.
    pub(crate) fn recipients<'e>(
        &self,
        addresses: impl IntoIterator<Item = &'e str>,
    ) -> Result<Vec<&Certificate>, CoreError> {
        let now = now();
        let mut found = Vec::new();
        for address in addresses {
            let address = address.to_lowercase();
            let before = found.len();
            found.extend(self.accepted.iter().filter(|certificate| {
                takes_mail(certificate, now) && emails(certificate).contains(&address)
            }));
            if found.len() == before {
                return Err(CoreError::invalid(format!(
                    "no S/MIME certificate for {address}"
                )));
            }
        }
        Ok(found)
    }
}

fn roots() -> &'static [TrustAnchor<'static>] {
    static ROOTS: OnceLock<Vec<TrustAnchor<'static>>> = OnceLock::new();
    ROOTS.get_or_init(|| {
        sections(include_bytes!("smime/roots.pem"), SectionKind::Certificate)
            .filter_map(|der| {
                webpki::anchor_from_trusted_cert(&CertificateDer::from(der))
                    .ok()
                    .map(|anchor| anchor.to_owned())
            })
            .collect()
    })
}

/// Whether `data` is S/MIME's to read rather than OpenPGP's: DER, which
/// starts with a SEQUENCE, or PEM. OpenPGP packets start with their high bit
/// set.
pub(crate) fn recognizes(data: &[u8]) -> bool {
    let text = String::from_utf8_lossy(data);
    data.first() == Some(&0x30)
        || (text.contains("-----BEGIN ") && !text.contains("-----BEGIN PGP"))
}

/// The private key and certificate in a PKCS #12 file, or in PEM: kept as
/// one PEM text, the key unprotected, the account's certificate first and
/// the authorities' after it. `Auth` when `password` doesn't open the file.
pub(crate) fn import_secret(data: &[u8], password: &str) -> Result<Vec<Key>, CoreError> {
    let (key, certificates) = if data.first() == Some(&0x30) {
        pkcs12(data, password)?
    } else {
        identity(data)?
    };
    let mut text = pem(
        "PRIVATE KEY",
        key.to_pkcs8_der().map_err(CoreError::protocol)?.as_bytes(),
    );
    for certificate in &certificates {
        text.push_str(&pem(
            "CERTIFICATE",
            &certificate.to_der().map_err(CoreError::protocol)?,
        ));
    }
    let [leaf, ..] = certificates.as_slice() else {
        return Err(CoreError::invalid("no certificate found"));
    };
    Ok(vec![info(text, leaf)?])
}

fn pkcs12(data: &[u8], password: &str) -> Result<(RsaPrivateKey, Vec<Certificate>), CoreError> {
    let store = p12_keystore::KeyStore::from_pkcs12(
        data,
        password,
        p12_keystore::Pkcs12ImportPolicy::Strict,
    )
    .map_err(|err| match err {
        p12_keystore::error::Error::MacError(_) => CoreError::Auth {
            message: "the password does not open the file".to_owned(),
        },
        err => CoreError::invalid(format!("not a PKCS #12 file: {err}")),
    })?;
    let (_, chain) = store
        .private_key_chain()
        .ok_or_else(|| CoreError::invalid("no private key found"))?;
    let key = RsaPrivateKey::from_pkcs8_der(chain.key().as_der())
        .map_err(|_| CoreError::invalid("only RSA keys are supported"))?;
    let certificates = chain
        .certs()
        .iter()
        .map(|certificate| Certificate::from_der(certificate.as_der()))
        .collect::<Result<_, _>>()
        .map_err(|err| CoreError::invalid(format!("not a certificate: {err}")))?;
    leaf_first(key, certificates)
}

/// The private key in PEM text and its certificates, the one that goes with
/// the key first.
fn identity(data: &[u8]) -> Result<(RsaPrivateKey, Vec<Certificate>), CoreError> {
    let key = sections(data, SectionKind::PrivateKey)
        .map(|der| RsaPrivateKey::from_pkcs8_der(&der).ok())
        .chain(
            sections(data, SectionKind::RsaPrivateKey)
                .map(|der| RsaPrivateKey::from_pkcs1_der(&der).ok()),
        )
        .next()
        .ok_or_else(|| CoreError::invalid("no private key found"))?
        .ok_or_else(|| CoreError::invalid("only RSA keys are supported"))?;
    let certificates = sections(data, SectionKind::Certificate)
        .filter_map(|der| Certificate::from_der(&der).ok())
        .collect();
    leaf_first(key, certificates)
}

fn leaf_first(
    key: RsaPrivateKey,
    mut certificates: Vec<Certificate>,
) -> Result<(RsaPrivateKey, Vec<Certificate>), CoreError> {
    let public = key.to_public_key();
    let leaf = certificates
        .iter()
        .position(|certificate| public_key(certificate).as_ref() == Some(&public))
        .ok_or_else(|| CoreError::invalid("no certificate for the private key"))?;
    certificates.swap(0, leaf);
    Ok((key, certificates))
}

fn public_key(certificate: &Certificate) -> Option<RsaPublicKey> {
    let spki = certificate
        .tbs_certificate()
        .subject_public_key_info()
        .to_der()
        .ok()?;
    RsaPublicKey::from_public_key_der(&spki).ok()
}

/// The certificates in `data` that name an address, each on its own: PEM,
/// DER, or the PKCS #7 bundle (`.p7c`) some programs export. Authorities'
/// certificates name none.
pub(crate) fn read_certificates(data: &[u8]) -> Result<Vec<Key>, CoreError> {
    let keys: Vec<Key> = certificates(data)
        .iter()
        .filter(|certificate| !emails(certificate).is_empty())
        .map(|certificate| {
            let der = certificate.to_der().map_err(CoreError::protocol)?;
            info(pem("CERTIFICATE", &der), certificate)
        })
        .collect::<Result<_, _>>()?;
    if keys.is_empty() {
        return Err(CoreError::invalid("no certificate naming an address found"));
    }
    Ok(keys)
}

fn certificates(data: &[u8]) -> Vec<Certificate> {
    if data.first() != Some(&0x30) {
        return sections(data, SectionKind::Certificate)
            .filter_map(|der| Certificate::from_der(&der).ok())
            .collect();
    }
    if let Ok(certificate) = Certificate::from_der(data) {
        return vec![certificate];
    }
    content_info(data)
        .as_ref()
        .and_then(signed_data)
        .map_or_else(Vec::new, |signed| {
            embedded(&signed).into_iter().cloned().collect()
        })
}

fn info(armored: String, certificate: &Certificate) -> Result<Key, CoreError> {
    let tbs = certificate.tbs_certificate();
    let subject = tbs.subject();
    let name = subject
        .common_name()
        .ok()
        .flatten()
        .map_or_else(|| subject.to_string(), |name| name.value().into_owned());
    Ok(Key {
        armored,
        fingerprint: fingerprint(&certificate.to_der().map_err(CoreError::protocol)?),
        emails: emails(certificate),
        user_ids: vec![name],
        created_at: i64::try_from(tbs.validity().not_before.to_unix_duration().as_secs())
            .unwrap_or_default(),
    })
}

/// SHA-256 of the certificate, upper-case hex, as certificate managers show it.
fn fingerprint(der: &[u8]) -> String {
    format!("{:X}", Sha256::digest(der))
}

/// The addresses in the subject alternative names, and the subject's
/// `emailAddress` older authorities still write, lower-cased.
fn emails(certificate: &Certificate) -> Vec<String> {
    let tbs = certificate.tbs_certificate();
    let mut found: Vec<String> = tbs
        .get_extension::<SubjectAltName>()
        .ok()
        .flatten()
        .map_or_else(Vec::new, |(_, names)| {
            names
                .0
                .iter()
                .filter_map(|name| match name {
                    GeneralName::Rfc822Name(address) => Some(address.as_str().to_lowercase()),
                    _ => None,
                })
                .collect()
        });
    if let Ok(Some(address)) = tbs.subject().email_address() {
        let address = address.as_str().to_lowercase();
        if !found.contains(&address) {
            found.push(address);
        }
    }
    found
}

fn sections(data: &[u8], kind: SectionKind) -> impl Iterator<Item = Vec<u8>> + '_ {
    <(SectionKind, Vec<u8>)>::pem_slice_iter(data)
        .map_while(Result::ok)
        .filter_map(move |(found, der)| (found == kind).then_some(der))
}

fn pem(label: &str, der: &[u8]) -> String {
    let lines = base64_lines(der, 64, "\n");
    format!("-----BEGIN {label}-----\n{lines}\n-----END {label}-----\n")
}

fn base64_lines(data: &[u8], width: usize, end: &str) -> String {
    STANDARD
        .encode(data)
        .as_bytes()
        .chunks(width)
        .map(String::from_utf8_lossy)
        .collect::<Vec<_>>()
        .join(end)
}

fn content_info(data: &[u8]) -> Option<ContentInfo> {
    let mut reader = der::SliceReader::new_with_encoding_rules(data, EncodingRules::Ber).ok()?;
    ContentInfo::decode(&mut reader).ok()
}

fn signed_data(info: &ContentInfo) -> Option<Signed> {
    (info.content_type == ID_SIGNED_DATA)
        .then(|| info.content.decode_as_encoding(EncodingRules::Ber).ok())
        .flatten()
}

fn embedded(signed: &Signed) -> Vec<&Certificate> {
    signed
        .certificates
        .iter()
        .flat_map(|set| set.0.iter())
        .filter_map(|choice| match choice {
            CertificateChoices::Certificate(certificate) => Some(certificate),
            CertificateChoices::Other(_) => None,
        })
        .collect()
}

/// What an `application/pkcs7-mime` part holds.
pub(crate) enum Unwrapped {
    /// The MIME entity it encrypted. `malleable` when CBC encrypted it: its
    /// ciphertext could have been changed to make it load an address that
    /// exfiltrates the rest (EFAIL).
    Decrypted {
        entity: Vec<u8>,
        malleable: bool,
    },
    Undecryptable,
    /// The MIME entity it signed.
    Signed {
        entity: Vec<u8>,
        check: SignatureCheck,
    },
}

/// `None` when `data` is neither encrypted nor signed data.
pub(crate) fn unwrap(data: &[u8], keys: &Keys, sender: &str) -> Option<Unwrapped> {
    let info = content_info(data)?;
    if let Some(signed) = signed_data(&info) {
        let entity = signed.encap_content_info.econtent.as_ref()?.as_bytes();
        return Some(Unwrapped::Signed {
            check: check(&signed, entity, keys, sender),
            entity: entity.to_vec(),
        });
    }
    let decrypted = if info.content_type == ID_ENVELOPED_DATA {
        decrypt(&info.content, keys)
    } else if info.content_type == ID_CT_AUTH_ENVELOPED_DATA {
        decrypt_authenticated(&info.content, keys)
    } else {
        return None;
    };
    Some(
        decrypted.map_or(Unwrapped::Undecryptable, |(entity, malleable)| {
            Unwrapped::Decrypted { entity, malleable }
        }),
    )
}

fn decrypt(content: &Any, keys: &Keys) -> Option<(Vec<u8>, bool)> {
    let data: EnvelopedData = content.decode_as_encoding(EncodingRules::Ber).ok()?;
    let key = content_key(&data.recip_infos, keys)?;
    let encrypted = data.encrypted_content;
    let ciphertext = encrypted.encrypted_content?;
    let algorithm = encrypted.content_enc_alg;
    let iv = algorithm.parameters?.decode_as::<OctetString>().ok()?;
    let (key, iv, ciphertext) = (key.as_slice(), iv.as_bytes(), ciphertext.as_bytes());
    let plaintext = match algorithm.oid {
        ID_AES_128_CBC => cbc::<aes::Aes128>(key, iv, ciphertext),
        ID_AES_192_CBC => cbc::<aes::Aes192>(key, iv, ciphertext),
        ID_AES_256_CBC => cbc::<aes::Aes256>(key, iv, ciphertext),
        DES_EDE_3_CBC => cbc::<des::TdesEde3>(key, iv, ciphertext),
        _ => None,
    }?;
    Some((plaintext, true))
}

fn cbc<C: BlockCipher + BlockDecryptMut>(key: &[u8], iv: &[u8], data: &[u8]) -> Option<Vec<u8>>
where
    cbc::Decryptor<C>: KeyIvInit,
{
    cbc::Decryptor::<C>::new_from_slices(key, iv)
        .ok()?
        .decrypt_padded_vec_mut::<Pkcs7>(data)
        .ok()
}

fn decrypt_authenticated(content: &Any, keys: &Keys) -> Option<(Vec<u8>, bool)> {
    let data: AuthEnvelopedData = content.decode_as_encoding(EncodingRules::Ber).ok()?;
    let key = content_key(&data.recip_infos, keys)?;
    let encrypted = data.auth_encrypted_content_info;
    let algorithm = encrypted.content_enc_alg;
    let params = algorithm.parameters?.decode_as::<GcmParams>().ok()?;
    let tag = data.mac.as_bytes();
    if usize::from(params.tag_length.unwrap_or(12)) != tag.len() {
        return None;
    }
    let message = [encrypted.encrypted_content?.as_bytes(), tag].concat();
    // Authenticated as the DER of the SET OF, not as the [1] it is sent under.
    let aad = data
        .auth_attrs
        .map(|attributes| attributes.to_der())
        .transpose()
        .ok()?
        .unwrap_or_default();
    let payload = Payload {
        msg: &message,
        aad: &aad,
    };
    let nonce = params.nonce.as_bytes();
    let plaintext = match (algorithm.oid, tag.len()) {
        (ID_AES_128_GCM, 12) => aead::<AesGcm<aes::Aes128, U12, U12>>(&key, nonce, payload),
        (ID_AES_128_GCM, 16) => aead::<aes_gcm::Aes128Gcm>(&key, nonce, payload),
        (ID_AES_256_GCM, 12) => aead::<AesGcm<aes::Aes256, U12, U12>>(&key, nonce, payload),
        (ID_AES_256_GCM, 16) => aead::<aes_gcm::Aes256Gcm>(&key, nonce, payload),
        _ => None,
    }?;
    Some((plaintext, false))
}

fn aead<A: Aead + KeyInit>(key: &[u8], nonce: &[u8], payload: Payload<'_, '_>) -> Option<Vec<u8>> {
    let nonce =
        GenericArray::<u8, <A as AeadCore>::NonceSize>::from_exact_iter(nonce.iter().copied())?;
    A::new_from_slice(key).ok()?.decrypt(&nonce, payload).ok()
}

/// The content-encryption key, from the recipient entry of one of the
/// account's certificates. Key agreement (EC keys) isn't supported.
fn content_key(infos: &RecipientInfos, keys: &Keys) -> Option<Vec<u8>> {
    infos.0.iter().find_map(|info| {
        let RecipientInfo::Ktri(info) = info else {
            return None;
        };
        let identity = keys.identities.iter().find(|identity| {
            let certificate = &identity.certificate;
            match &info.rid {
                RecipientIdentifier::IssuerAndSerialNumber(id) => issued(certificate, id),
                RecipientIdentifier::SubjectKeyIdentifier(id) => key_id(certificate, id),
            }
        })?;
        let encrypted = info.enc_key.as_bytes();
        let algorithm = &info.key_enc_alg;
        if algorithm.oid == RSA_ENCRYPTION {
            identity.key.decrypt(Pkcs1v15Encrypt, encrypted).ok()
        } else if algorithm.oid == ID_RSAES_OAEP {
            identity
                .key
                .decrypt(oaep(algorithm.parameters.as_ref())?, encrypted)
                .ok()
        } else {
            None
        }
    })
}

fn oaep(params: Option<&Any>) -> Option<Oaep> {
    let params = match params {
        Some(params) => params.decode_as::<OaepParams>().ok()?,
        None => OaepParams {
            hash: None,
            mask: None,
            label: None,
        },
    };
    let mask_hash = match params.mask {
        Some(mask) if mask.oid == ID_MGF_1 => Some(
            mask.parameters?
                .decode_as::<AlgorithmIdentifierOwned>()
                .ok()?,
        ),
        Some(_) => return None,
        None => None,
    };
    if params.label.is_some() {
        // Nothing sends one.
        return None;
    }
    Some(Oaep {
        digest: dyn_digest(params.hash.as_ref())?,
        mgf_digest: dyn_digest(mask_hash.as_ref())?,
        label: None,
    })
}

fn dyn_digest(
    algorithm: Option<&AlgorithmIdentifierOwned>,
) -> Option<Box<dyn DynDigest + Send + Sync>> {
    Some(
        match algorithm.map_or(ID_SHA_1, |algorithm| algorithm.oid) {
            ID_SHA_1 => Box::new(sha1::Sha1::new()),
            ID_SHA_256 => Box::new(Sha256::new()),
            ID_SHA_384 => Box::new(Sha384::new()),
            ID_SHA_512 => Box::new(Sha512::new()),
            _ => return None,
        },
    )
}

fn issued(certificate: &Certificate, id: &IssuerAndSerialNumber) -> bool {
    let tbs = certificate.tbs_certificate();
    *tbs.issuer() == id.issuer && *tbs.serial_number() == id.serial_number
}

fn key_id(certificate: &Certificate, id: &SubjectKeyIdentifier) -> bool {
    certificate
        .tbs_certificate()
        .get_extension::<SubjectKeyIdentifier>()
        .ok()
        .flatten()
        .is_some_and(|(_, own)| own == *id)
}

/// A detached signature (`application/pkcs7-signature`) over `content`.
pub(crate) fn verify_detached(
    content: &[u8],
    signature: &[u8],
    keys: &Keys,
    sender: &str,
) -> SignatureCheck {
    content_info(signature)
        .as_ref()
        .and_then(signed_data)
        .map_or(unidentified(SignatureStatus::Invalid), |signed| {
            check(&signed, content, keys, sender)
        })
}

const fn unidentified(status: SignatureStatus) -> SignatureCheck {
    SignatureCheck {
        status,
        fingerprint: None,
        certificate: None,
    }
}

/// The signer's certificate is the one the message carries, or one already
/// accepted. It is trusted when, at the time it says it signed, it is
/// accepted and valid, or it chains to an authority for mail.
fn check(data: &Signed, content: &[u8], keys: &Keys, sender: &str) -> SignatureCheck {
    let embedded = embedded(data);
    let signer = data.signer_infos.0.iter().next();
    let certificate = signer.and_then(|signer| {
        embedded
            .iter()
            .copied()
            .chain(&keys.accepted)
            .find(|certificate| match &signer.sid {
                SignerIdentifier::IssuerAndSerialNumber(id) => issued(certificate, id),
                SignerIdentifier::SubjectKeyIdentifier(id) => key_id(certificate, id),
            })
    });
    let (Some(signer), Some(certificate)) = (signer, certificate) else {
        return unidentified(SignatureStatus::UnknownKey);
    };
    let Ok(der) = certificate.to_der() else {
        return unidentified(SignatureStatus::Invalid);
    };
    let content_type = &data.encap_content_info.econtent_type;
    let at = signed_at(signer);
    let accepted = keys.accepted.contains(certificate) && valid_at(certificate, at);
    let status = if !holds(signer, content_type, content, &der) {
        SignatureStatus::Invalid
    } else if !accepted && !chains(&der, &embedded, at, keys) {
        SignatureStatus::Untrusted
    } else if !emails(certificate).iter().any(|email| email == sender) {
        SignatureStatus::OtherSigner
    } else {
        SignatureStatus::Valid
    };
    SignatureCheck {
        status,
        fingerprint: Some(fingerprint(&der)),
        certificate: Some(pem("CERTIFICATE", &der)),
    }
}

/// Whether the signature is the certificate's over `content`, through the
/// signed attributes when there are: SHA-1 and other digests no longer
/// trusted don't hold.
fn holds(
    signer: &SignerInfo,
    content_type: &ObjectIdentifier,
    content: &[u8],
    certificate: &[u8],
) -> bool {
    let Some((digest, algorithms)) = digest(&signer.digest_alg.oid, content) else {
        return false;
    };
    let message = match &signer.signed_attrs {
        Some(attributes) => {
            let digested = attribute::<OctetString>(attributes, ID_MESSAGE_DIGEST)
                .is_some_and(|value| value.as_bytes() == digest);
            let typed = attribute::<ObjectIdentifier>(attributes, ID_CONTENT_TYPE)
                .is_some_and(|value| value == *content_type);
            match attributes.to_der() {
                Ok(der) if digested && typed => der,
                _ => return false,
            }
        }
        None if *content_type == ID_DATA => content.to_vec(),
        None => return false,
    };
    let certificate = CertificateDer::from(certificate);
    let Ok(certificate) = EndEntityCert::try_from(&certificate) else {
        return false;
    };
    algorithms.iter().any(|algorithm| {
        certificate
            .verify_signature(*algorithm, &message, signer.signature.as_bytes())
            .is_ok()
    })
}

type Algorithms = &'static [&'static dyn SignatureVerificationAlgorithm];

/// The digest of `content`, and the signature algorithms that go with it.
fn digest(algorithm: &ObjectIdentifier, content: &[u8]) -> Option<(Vec<u8>, Algorithms)> {
    static WITH_SHA256: Algorithms = &[
        algorithms::RSA_PKCS1_2048_8192_SHA256,
        algorithms::RSA_PSS_2048_8192_SHA256_LEGACY_KEY,
        algorithms::ECDSA_P256_SHA256,
        algorithms::ECDSA_P384_SHA256,
    ];
    static WITH_SHA384: Algorithms = &[
        algorithms::RSA_PKCS1_2048_8192_SHA384,
        algorithms::RSA_PSS_2048_8192_SHA384_LEGACY_KEY,
        algorithms::ECDSA_P384_SHA384,
        algorithms::ECDSA_P256_SHA384,
    ];
    static WITH_SHA512: Algorithms = &[
        algorithms::RSA_PKCS1_2048_8192_SHA512,
        algorithms::RSA_PSS_2048_8192_SHA512_LEGACY_KEY,
        algorithms::ED25519,
    ];
    Some(match *algorithm {
        ID_SHA_256 => (Sha256::digest(content).to_vec(), WITH_SHA256),
        ID_SHA_384 => (Sha384::digest(content).to_vec(), WITH_SHA384),
        ID_SHA_512 => (Sha512::digest(content).to_vec(), WITH_SHA512),
        _ => return None,
    })
}

fn attribute<T: DecodeOwned>(attributes: &SignedAttributes, oid: ObjectIdentifier) -> Option<T> {
    let value = attributes
        .iter()
        .find(|attribute| attribute.oid == oid)?
        .values
        .iter()
        .next()?;
    T::from_der(&value.to_der().ok()?).ok()
}

fn chains(der: &[u8], embedded: &[&Certificate], at: Duration, keys: &Keys) -> bool {
    let der = CertificateDer::from(der);
    let Ok(certificate) = EndEntityCert::try_from(&der) else {
        return false;
    };
    let intermediates: Vec<CertificateDer<'_>> = embedded
        .iter()
        .filter_map(|certificate| certificate.to_der().ok())
        .map(CertificateDer::from)
        .collect();
    certificate
        .verify_for_usage(
            webpki::ALL_VERIFICATION_ALGS,
            &keys.anchors,
            &intermediates,
            UnixTime::since_unix_epoch(at),
            webpki::KeyUsage::required_if_present(EMAIL_PROTECTION),
            None,
            None,
        )
        .is_ok()
}

/// The time the signer says it signed, unless that is to come.
fn signed_at(signer: &SignerInfo) -> Duration {
    let now = now();
    signer
        .signed_attrs
        .as_ref()
        .and_then(|attributes| attribute::<Time>(attributes, ID_SIGNING_TIME))
        .map(Time::to_unix_duration)
        .filter(|at| *at <= now)
        .unwrap_or(now)
}

fn now() -> Duration {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .unwrap_or_default()
}

/// Valid at `at`, with an RSA key that its usages, when it lists them, allow
/// to encrypt with: a certificate for signing only can't open mail.
fn takes_mail(certificate: &Certificate, at: Duration) -> bool {
    let encipherment = certificate
        .tbs_certificate()
        .get_extension::<KeyUsage>()
        .ok()
        .flatten()
        .is_none_or(|(_, usage)| usage.key_encipherment());
    encipherment && valid_at(certificate, at) && public_key(certificate).is_some()
}

fn valid_at(certificate: &Certificate, at: Duration) -> bool {
    let validity = certificate.tbs_certificate().validity();
    validity.not_before.to_unix_duration() <= at && at <= validity.not_after.to_unix_duration()
}

/// `content`, a MIME entity, as RFC 8551 `multipart/signed` by the account's
/// certificate for `from`. Written by hand: the content must stay the bytes
/// signed.
pub(crate) fn sign(content: &[u8], keys: &Keys, from: &str) -> Result<Vec<u8>, Box<dyn Error>> {
    let identity = keys
        .signer(from)
        .ok_or("the sender has no valid S/MIME certificate")?;
    let signature = signature(content, identity)?;
    let boundary = uuid::Uuid::new_v4().simple();
    let lines = base64_lines(&signature, 76, "\r\n");
    Ok([
        format!(
            "Content-Type: multipart/signed; protocol=\"application/pkcs7-signature\"; \
             micalg=sha-256; boundary=\"{boundary}\"\r\n\r\n--{boundary}\r\n"
        )
        .as_bytes(),
        content,
        format!(
            "\r\n--{boundary}\r\nContent-Type: application/pkcs7-signature; name=smime.p7s\r\n\
             Content-Transfer-Encoding: base64\r\n\
             Content-Disposition: attachment; filename=smime.p7s\r\n\r\n\
             {lines}\r\n--{boundary}--\r\n"
        )
        .as_bytes(),
    ]
    .concat())
}

/// The detached `SignedData`, with the signing time and the account's
/// certificate and authorities.
fn signature(content: &[u8], identity: &Identity) -> Result<Vec<u8>, Box<dyn Error>> {
    let attributes: SignedAttributes = SetOfVec::try_from(vec![
        signed_attribute(ID_CONTENT_TYPE, &ID_DATA)?,
        signed_attribute(
            ID_MESSAGE_DIGEST,
            &OctetString::new(Sha256::digest(content).to_vec())?,
        )?,
        signed_attribute(
            ID_SIGNING_TIME,
            &Time::UtcTime(UtcTime::from_unix_duration(now())?),
        )?,
    ])?;
    let signature = identity.key.sign(
        Pkcs1v15Sign::new::<Sha256>(),
        &Sha256::digest(attributes.to_der()?),
    )?;
    let sha256 = AlgorithmIdentifierOwned {
        oid: ID_SHA_256,
        parameters: None,
    };
    let signer = SignerInfo {
        version: CmsVersion::V1,
        sid: SignerIdentifier::IssuerAndSerialNumber(issuer_and_serial(&identity.certificate)),
        digest_alg: sha256.clone(),
        signed_attrs: Some(attributes),
        signature_algorithm: rsa_encryption(),
        signature: OctetString::new(signature)?,
        unsigned_attrs: None,
    };
    let data = SignedData {
        version: CmsVersion::V1,
        digest_algorithms: SetOfVec::try_from(vec![sha256])?,
        encap_content_info: EncapsulatedContentInfo {
            econtent_type: ID_DATA,
            econtent: None,
        },
        certificates: Some(CertificateSet::try_from(
            std::iter::once(&identity.certificate)
                .chain(&identity.chain)
                .cloned()
                .map(CertificateChoices::Certificate)
                .collect::<Vec<_>>(),
        )?),
        crls: None,
        signer_infos: SignerInfos::try_from(vec![signer])?,
    };
    Ok(ContentInfo {
        content_type: ID_SIGNED_DATA,
        content: Any::encode_from(&data)?,
    }
    .to_der()?)
}

fn signed_attribute(
    oid: ObjectIdentifier,
    value: &(impl EncodeValue + Tagged),
) -> der::Result<Attribute> {
    Ok(Attribute {
        oid,
        values: SetOfVec::try_from(vec![Any::encode_from(value)?])?,
    })
}

fn issuer_and_serial(certificate: &Certificate) -> IssuerAndSerialNumber {
    let tbs = certificate.tbs_certificate();
    IssuerAndSerialNumber {
        issuer: tbs.issuer().clone(),
        serial_number: tbs.serial_number().clone(),
    }
}

fn rsa_encryption() -> AlgorithmIdentifierOwned {
    AlgorithmIdentifierOwned {
        oid: RSA_ENCRYPTION,
        parameters: Some(Any::null()),
    }
}

/// `EnvelopedData` of `content` for `recipients` and the account's own
/// certificates, so its Sent copy opens too: AES-256-CBC, its key encrypted
/// with RSA PKCS #1 v1.5, as Thunderbird and Outlook send it.
pub(crate) fn encrypt(
    content: &[u8],
    recipients: &[&Certificate],
    keys: &Keys,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let (mut key, mut iv) = ([0; 32], [0; 16]);
    OsRng.fill_bytes(&mut key);
    OsRng.fill_bytes(&mut iv);
    let ciphertext = cbc::Encryptor::<aes::Aes256>::new_from_slices(&key, &iv)?
        .encrypt_padded_vec_mut::<Pkcs7>(content);
    // A certificate named twice, such as the sender's when they wrote to themselves, is encrypted to once.
    let mut to: Vec<&Certificate> = Vec::new();
    for certificate in recipients
        .iter()
        .copied()
        .chain(keys.identities.iter().map(|identity| &identity.certificate))
    {
        if !to.contains(&certificate) {
            to.push(certificate);
        }
    }
    let infos = to
        .into_iter()
        .map(|certificate| {
            let public = public_key(certificate).ok_or("only RSA certificates are supported")?;
            Ok(RecipientInfo::Ktri(KeyTransRecipientInfo {
                version: CmsVersion::V0,
                rid: RecipientIdentifier::IssuerAndSerialNumber(issuer_and_serial(certificate)),
                key_enc_alg: rsa_encryption(),
                enc_key: OctetString::new(public.encrypt(&mut OsRng, Pkcs1v15Encrypt, &key)?)?,
            }))
        })
        .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
    let data = EnvelopedData {
        version: CmsVersion::V0,
        originator_info: None,
        recip_infos: RecipientInfos::try_from(infos)?,
        encrypted_content: EncryptedContentInfo {
            content_type: ID_DATA,
            content_enc_alg: AlgorithmIdentifierOwned {
                oid: ID_AES_256_CBC,
                parameters: Some(Any::encode_from(&OctetString::new(iv)?)?),
            },
            encrypted_content: Some(OctetString::new(ciphertext)?),
        },
        unprotected_attrs: None,
    };
    Ok(ContentInfo {
        content_type: ID_ENVELOPED_DATA,
        content: Any::encode_from(&data)?,
    }
    .to_der()?)
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use mail_parser::MessageParser;
    use rustls::pki_types::CertificateDer;

    use super::{Keys, import_secret, read_certificates, recognizes, sign, verify_detached};
    use crate::{
        error::CoreError,
        types::{Keyring, SignatureStatus},
    };

    const CA: &[u8] = include_bytes!("../testdata/smime/ca.pem");

    /// Trusting the test authority alone.
    fn keys(public: &[&[u8]]) -> Keys {
        let ca = super::sections(CA, rustls::pki_types::pem::SectionKind::Certificate)
            .next()
            .expect("the authority");
        let anchor = webpki::anchor_from_trusted_cert(&CertificateDer::from(ca))
            .expect("an anchor")
            .to_owned();
        let keyring = Keyring {
            secret: Vec::new(),
            public: public
                .iter()
                .map(|pem| String::from_utf8_lossy(pem).into_owned())
                .collect(),
        };
        Keys::trusting(&keyring, Cow::Owned(vec![anchor]))
    }

    fn status(raw: &[u8], keys: &Keys) -> SignatureStatus {
        let message = MessageParser::new().parse(raw).expect("a message");
        let part = message.root_part();
        let mut children = part.children();
        let content = children.next().expect("the content").raw();
        let signature = children.next().expect("the signature").decoded();
        verify_detached(content, &signature, keys, "ada@example.org").status
    }

    #[test]
    fn a_certificate_an_authority_issued_for_mail_is_trusted_while_valid() {
        let keys = keys(&[]);
        let signed = include_bytes!("../testdata/smime/signed.eml");
        assert_eq!(status(signed, &keys), SignatureStatus::Valid);
        for (name, raw) in [
            (
                "for servers",
                &include_bytes!("../testdata/smime/server-signed.eml")[..],
            ),
            (
                "expired",
                include_bytes!("../testdata/smime/expired-signed.eml"),
            ),
            (
                "self-signed",
                include_bytes!("../testdata/smime/self-signed.eml"),
            ),
        ] {
            assert_eq!(status(raw, &keys), SignatureStatus::Untrusted, "{name}");
        }
    }

    #[test]
    fn every_authority_mozilla_trusts_for_mail_is_read() {
        let listed = include_str!("smime/roots.pem")
            .matches("-----BEGIN CERTIFICATE-----")
            .count();
        assert!(listed > 50, "{listed}");
        assert_eq!(super::roots().len(), listed);
    }

    #[test]
    fn a_certificate_the_user_accepted_is_trusted_as_it_is_while_valid() {
        let raw = include_bytes!("../testdata/smime/self-signed.eml");
        let accepted = keys(&[include_bytes!("../testdata/smime/mallory.pem")]);
        assert_eq!(status(raw, &accepted), SignatureStatus::Valid);
        let raw = include_bytes!("../testdata/smime/expired-signed.eml");
        let accepted = keys(&[include_bytes!("../testdata/smime/expired.pem")]);
        assert_eq!(status(raw, &accepted), SignatureStatus::Untrusted);
    }

    #[test]
    fn mail_is_signed_with_a_certificate_valid_now_with_what_its_authority_needs() {
        let identities = |secret: &[&str]| {
            Keys::new(&Keyring {
                secret: secret.iter().map(|&text| text.to_owned()).collect(),
                public: Vec::new(),
            })
        };
        let expired = include_str!("../testdata/smime/expired-identity.pem");
        let ada = identities(&[expired, include_str!("../testdata/smime/ada-identity.pem")]);
        let content = b"Content-Type: text/plain\r\n\r\nSigned here.\r\n";
        let signed = sign(content, &ada, "ada@example.org").expect("signed");
        assert_eq!(status(&signed, &keys(&[])), SignatureStatus::Valid);
        let text = String::from_utf8(signed).expect("text");
        let changed = text.replace("Signed here.", "Signed there");
        assert_eq!(
            status(changed.as_bytes(), &keys(&[])),
            SignatureStatus::Invalid
        );
        assert!(!identities(&[expired]).has_own());
    }

    #[test]
    fn mail_is_encrypted_only_to_certificates_that_can_open_it() {
        let ada = |certificate: &[u8]| keys(&[certificate]).recipients(["ada@example.org"]).is_ok();
        assert!(ada(include_bytes!("../testdata/smime/ada.pem")));
        assert!(!ada(include_bytes!("../testdata/smime/signing.pem")));
        assert!(!ada(include_bytes!("../testdata/smime/expired.pem")));
    }

    #[test]
    fn an_identity_opens_from_pkcs12_old_and_new_and_from_pem() {
        let p12 = include_bytes!("../testdata/smime/bob.p12");
        assert!(matches!(
            import_secret(p12, "wrong"),
            Err(CoreError::Auth { .. })
        ));
        let [key] = import_secret(p12, "bob-password")
            .expect("opened")
            .try_into()
            .ok()
            .expect("one key");
        assert_eq!(key.emails, ["bob@example.org"]);
        assert_eq!(key.user_ids, ["Bob"]);
        assert!(key.armored.starts_with("-----BEGIN PRIVATE KEY-----"));
        assert_eq!(key.armored.matches("BEGIN CERTIFICATE").count(), 2);

        let legacy = import_secret(
            include_bytes!("../testdata/smime/bob-legacy.p12"),
            "bob-password",
        )
        .expect("opened");
        let pem = import_secret(include_bytes!("../testdata/smime/bob.pem"), "").expect("read");
        let again = import_secret(key.armored.as_bytes(), "").expect("read");
        for keys in [legacy, pem, again] {
            assert_eq!(keys[0].fingerprint, key.fingerprint);
        }
    }

    #[test]
    fn only_certificates_naming_an_address_are_read() {
        let bundle = include_bytes!("../testdata/smime/bob.pem");
        let [bob] = read_certificates(bundle)
            .expect("read")
            .try_into()
            .ok()
            .expect("Bob's alone");
        assert_eq!(bob.emails, ["bob@example.org"]);
        assert!(!bob.armored.contains("PRIVATE KEY"));
        assert!(matches!(
            read_certificates(CA),
            Err(CoreError::Invalid { .. })
        ));
        assert!(recognizes(bundle));
        assert!(!recognizes(include_bytes!("../testdata/pgp/alice.pub.asc")));
        assert!(!recognizes(include_bytes!("../testdata/pgp/bob.sec.asc")));
    }
}
