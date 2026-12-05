# Privacy policy

mailbowox has no accounts of its own, no ads and no analytics.

## What the app reads

Your email address and your mail, from the servers of the accounts you add. An account that signs in with Google or Microsoft gives the app permission to read, send and organise its mail over IMAP and SMTP.

The app uses this only to show, search, send and organise your mail. It is not sold, not used for ads or to train AI, and not read by people.

## Where it is kept

On your device: your mail, your passwords, your OpenPGP keys and S/MIME certificates and your correspondents' public keys and certificates (including those kept from signed mail an authority vouched for, and the OpenPGP keys their mail announced, or gave of other recipients, through Autocrypt), and for a Google or Microsoft account the token that keeps you signed in. Encrypted mail the app opened is kept decrypted on the device, so search finds it. Mail from an account with an OpenPGP key carries its public key, so recipients can encrypt to you, and encrypted mail to several people also carries, inside the encryption, the keys of the visible recipients; you can turn this off. An Autocrypt Setup Message you choose to send puts your secret key, encrypted with a code only your device shows, in your inbox at your provider. Mail you encrypt waits unencrypted on the device until it is sent; what reaches your provider, Sent and Drafts included, is encrypted except for its subject and addresses. The phone and desktop apps connect to your provider directly. The web app connects through a relay that only forwards encrypted traffic.

Two opt-in features use our gateway:

- **Account sync** encrypts your account settings on your device before uploading them, so the gateway can't read them. For a Google or Microsoft account they include the sign-in token. Your OpenPGP secret keys and S/MIME private keys sync with them.
- **New-mail notifications** have the gateway watch your inbox, so it holds your mail password and its operator could read your mail. Google and Microsoft accounts can't use them: the device checks those itself.

[SECURITY.md](SECURITY.md) has the details.

## What other services see

- **Adding an account:** your address's domain goes to Cloudflare and to Thunderbird's provider list, and your address to your domain's own settings server if it has one.
- **Contact pictures** (on by default; Settings, Privacy turns them off): Gravatar learns which addresses you look at, and for company addresses Cloudflare and the company's website learn the domain. They never see your messages.
- **Remote images** stay blocked until you allow them. Tracking pixels are removed even then: images too small to see or hidden, and images from known tracking services. The message says which service or domain they reported to.
- **Crash reports** (off by default) go to Sentry. Addresses, links and passwords are removed first, but an error from a mail server can still quote part of a message, such as its subject.

## Google user data

mailbowox's use and transfer of information received from Google APIs to any other app will adhere to the [Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy), including the Limited Use requirements.

## Deleting your data

- **On your device:** remove the account or uninstall the app.
- **Notifications:** turn them off or remove the account. The gateway deletes the address, server, username, password and device token. It also does when the password stops working or the app is uninstalled.
- **Sync:** Settings, Devices, Delete synced data. With a passphrase, the blob holding the old vault key stays.
- **Crash reports:** turn them off in Settings. Sent reports are deleted when Sentry's retention period ends.
- **Sign-in access:** revoke it for Google at https://myaccount.google.com/permissions and for Microsoft at https://account.live.com/consent/Manage.

If you no longer have the app, or for any question, open an [issue](https://git.ow-ops.eu/ow-ops/mailbowox/issues) without your address in it.
