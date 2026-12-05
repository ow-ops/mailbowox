# Security

## Reporting a vulnerability

No details in a public issue. Open one on https://git.ow-ops.eu/ow-ops/mailbowox that only says you have a security report and asks for a private channel. Include the affected version or commit, not the details.

We aim to acknowledge within a week and say what we'll do within a month.

## Threat model

### Without a gateway

The app and the Rust core connect straight to your IMAP, SMTP and CardDAV servers over TLS (rustls, Mozilla root store). Passwords sit in the device's secure storage. Gmail, Outlook and Microsoft 365 accounts sign in on Google's or Microsoft's page instead (OAuth 2.0 with PKCE): the device keeps the refresh token where a password would be, and sends the server short-lived access tokens. Message HTML is sanitised, remote images are blocked unless you allow them, tracking pixels are removed even then, and the message web view has JavaScript off and a content security policy.

OpenPGP (rPGP) opens mail encrypted to your keys and checks signatures, for PGP/MIME and inline messages, and only when the whole message was encrypted or signed. No plaintext is shown before the integrity check passed. A signature counts as the sender's when the key that made it names the From address; the app doesn't check expiry, revocation or a web of trust. Secret keys are kept without their passphrase, sealed with XChaCha20-Poly1305 under a key in the device's secure storage; in the web app that storage is readable by script running in the page. Opened mail is stored decrypted on the device, so search can find it. Mail you send encrypted is signed with your key and encrypted to every key saved for each recipient and to yours (PGP/MIME, SEIPD v1, AES-256), without checking expiry or revocation; the subject and other headers stay readable. Each Bcc recipient gets a separate copy encrypted to their keys and yours, so the others can't see who else could read it. Drafts saved to the server are encrypted to your key only. Until it goes out, the message waits in plaintext on the device, like the drafts you type.

S/MIME (RustCrypto `cms`, webpki) opens mail encrypted to your certificate (RSA, PKCS #1 v1.5 or OAEP; AES-CBC, AES-GCM or 3DES) and checks signatures, opaque or detached, again only for the whole message. Mail encrypted with CBC can be changed in transit without the change being detected, which is how EFAIL leaks a message to an address the attacker planted, so it never loads remote content, whatever the setting; AES-GCM mail is checked whole before it shows. A signature counts as the sender's when it holds over the content with a digest other than SHA-1, its certificate names the From address, and that certificate either chains to an authority Mozilla trusts for mail (with the email protection usage, when it lists usages) or is one you trusted and within its validity dates. Both are checked at the signing time the signature claims, when that isn't in the future, so old mail stays verified after its certificate expired, and a signature back-dated with an expired certificate's key passes too. A certificate that chained to an authority is kept, so you can write back encrypted, and from then on is trusted as it is. Revocation isn't checked, nor are EC key agreement and compressed messages supported. The list of authorities is part of the app (`crates/core/src/smime/roots.pem`, from Mozilla's CCADB through `crates/core/scripts/email-roots.mjs`) and changes with app updates. Your S/MIME private key is imported from PKCS #12 or PEM and kept like the OpenPGP keys, without its password. Mail you send encrypted goes out with OpenPGP when you have a key and every recipient has one, otherwise with S/MIME when every recipient has a certificate valid now whose usages allow encryption: signed with a certificate of yours valid now, the one naming the From address when there is (SHA-256, RSA PKCS #1 v1.5, your authorities' certificates attached), then encrypted with AES-256-CBC, its key encrypted with RSA PKCS #1 v1.5 to each recipient's certificates and yours, which is what every S/MIME program reads. Bcc copies and drafts are handled as with OpenPGP.

Autocrypt Level 1: mail from an account with an OpenPGP key carries its public key in an `Autocrypt` header (primary key, one user ID, one encryption subkey), unless turned off in the account's encryption settings, and `prefer-encrypt=mutual` when the account asks for it. The app reads the same header on synced mail with one sender, not from Junk, reports or your own addresses, and keeps the newest key each address announced. Those keys are only encrypted to when no key or certificate of the address is saved, and never make a signature valid. Nothing checks that a header came from its address: whoever can change mail in transit, or send mail in someone's name, can announce their own key for them, and encrypted replies then go to that key. Comparing fingerprints is the defence, as with any key. Encryption turns itself on when you and every recipient prefer it and the keys are fresh, or when replying to encrypted mail; a key older than 35 days next to newer mail without one is flagged.

No project server is involved. Your provider sees your mail, as always. Adding an account looks up its servers: the address's domain goes to Cloudflare (DNS over HTTPS) and to Thunderbird's provider database, and the full address to the domain's own autoconfig server when it has one. No password is sent until you sign in.

Contact pictures are on by default and can be turned off in Settings: for each address shown, the app asks Gravatar for a picture (by the address's SHA-256 hash), then, for a company address, Cloudflare's DNS resolver for the domain's BIMI logo and the company's website for its icon. Those services learn the addresses and domains you look at. What is found is kept on the device for a month.

Crash reports are opt-in and off by default; [apps/app/README.md](apps/app/README.md#crash-reporting) says what they hold.

### The gateway (`crates/gateway`)

The gateway is optional and self-hostable. Three jobs:

- **Relay (web build only).** Browsers can't open TCP connections, so the web build goes through the relay, which pipes WebSocket frames to the mail server. TLS ends in the browser's WASM, so the relay carries ciphertext. It logs only byte counts and refuses private and loopback targets.
- **Vault (sync, opt-in).** Accounts, servers, passwords, refresh tokens, OpenPGP secret keys and S/MIME private keys are encrypted on the device with XChaCha20-Poly1305 before upload. The key comes from a passphrase (Argon2id) or from scanning a code on a linked device (X25519, with a number to compare on both screens). The gateway stores an opaque blob under an id derived from the key, guarded by a bearer secret it keeps only as a hash. It sees the blob's size, when it changes and the client's IP, not the contents. Lose the passphrase and every linked device and the vault is gone. Deleting the synced data from a device empties the vault on the gateway for all of them; setting sync up again starts a new vault under a new key. The passphrase's own blob stays, holding the key of the emptied vault.
  With a passphrase, a second blob holds the vault key, under an id derived from the passphrase and the email address. **A gateway operator who knows your address can test passphrases against that id offline**, at the cost of one Argon2id run (19 MiB, 2 passes) per guess, so the passphrase is all that protects the vault from the operator: use a long random one.
- **Push (notifications, opt-in per account).** To watch an inbox the gateway logs in to it, so it holds the account's IMAP password, encrypted at rest with a key the operator sets (`PUSH_SECRET_KEY`). **A gateway operator with that key, or with access to the running process, can read the mail of every account registered for push.** Accounts that sign in with OAuth can't be registered: their tokens never leave the devices. Use a gateway you run or trust, and an app password if your provider offers one. A ping leaves the gateway: a hash of the address and the unread count, sent through Apple's or Google's push service, which also see the device token. It also sends the newest message's sender, subject and preview, encrypted to a key only the device holds.

### Out of scope

- A compromised device, or a malicious app or keyboard on it.
- Your mail provider.
- Metadata TLS doesn't hide, like which servers your device talks to.

## Supported versions

Only the latest release and `main` receive fixes.
