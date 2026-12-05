import { accountConfig, type Account } from '@/accounts/store';
import { core, type Draft, type Keyring } from '@/core';
import { getSyncedKeys, secretKeysOf } from '@/encryption/keys';
import { publicHalf } from '@/encryption/public-keys';
import { t } from '@/i18n';

import { roleMailbox } from './mailboxes';
import { withSession } from './session';
import { mailStore } from './store';
import { syncMailbox } from './sync';

// What encrypting from `account` to `addresses` takes, and whether the recipients' apps ask for it: the composer
// shows the plan that sending follows. Your other accounts' keys count as recipients' keys, by their public halves.
export async function encryptionPlan(account: Account, addresses: string[], reply: boolean) {
  const own = Object.values(await getSyncedKeys()).flatMap(({ key }) => (key ? [publicHalf(key).armored] : []));
  const secret = await secretKeysOf(account.id);
  return (await mailStore()).encryptionPlan(secret, own, addresses, account.autocrypt === 'mutual', reply);
}

// Read when the message goes out, so a key saved while it waited in the outbox counts. Plain mail still takes the
// account's keys, for its Autocrypt header.
async function keyringFor(account: Account, draft: Draft): Promise<Keyring> {
  if (!draft.encrypt) return { secret: account.autocrypt === 'off' ? [] : await secretKeysOf(account.id), public: [] };
  const recipients = [...draft.to, ...draft.cc, ...draft.bcc].map((a) => a.email);
  return (await encryptionPlan(account, recipients, false)).keyring;
}

// Resolves to false when the message went out but no copy could be filed in Sent. Nothing after the send may throw:
// the outbox would take it for a failed send and send the message again.
export async function deliver(account: Account, draft: Draft) {
  const autocrypt = account.autocrypt === 'off' ? undefined : (account.autocrypt ?? 'noPreference');
  const raw = await core.sendMessage(await accountConfig(account), draft, await keyringFor(account, draft), autocrypt);
  try {
    const sent = await roleMailbox(account.id, 'sent');
    if (!sent) return false;
    await withSession(account.id, (s) => s.append(sent, raw, { seen: true }));
    // Brings the copy into its conversation now; if this fails, the watcher's next sync of Sent does it.
    syncMailbox({ account: account.id, mailbox: sent }).catch(() => {});
    return true;
  } catch {
    return false;
  }
}

// With `sendAt` (Unix seconds), any of your devices sends it once it is due; returns the Drafts mailbox.
export async function saveDraft(account: Account, draft: Draft, sendAt?: number) {
  const drafts = await roleMailbox(account.id, 'drafts');
  if (!drafts) throw new Error(t('compose.errors.noDrafts'));
  // An encrypted draft opens with the account's keys alone.
  const raw = await core.buildMessage(draft, { secret: await secretKeysOf(account.id), public: [] }, sendAt);
  await withSession(account.id, async (s) => {
    // The device that sends it claims it with a keyword of its own, which the server must keep.
    if (sendAt !== undefined && !(await s.canSchedule(drafts))) throw new Error(t('compose.errors.cannotSchedule'));
    await s.append(drafts, raw, { draft: true, seen: true });
  });
  return drafts;
}
