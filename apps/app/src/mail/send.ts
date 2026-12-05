import { accountConfig, type Account } from '@/accounts/store';
import { core, type Draft, type Keyring } from '@/core';
import { getSyncedKeys, secretKeysOf } from '@/encryption/keys';
import { publicHalf } from '@/encryption/public-keys';
import { t } from '@/i18n';

import { roleMailbox } from './mailboxes';
import { withSession } from './session';
import { mailStore } from './store';
import { syncMailbox } from './sync';

// Read when the message goes out, so a key saved while it waited in the outbox counts. Your other accounts'
// keys count as recipients' keys, by their public halves.
async function keyringFor(account: Account, draft: Draft): Promise<Keyring> {
  if (!draft.encrypt) return { secret: [], public: [] };
  const recipients = new Set([...draft.to, ...draft.cc, ...draft.bcc].map((a) => a.email.toLowerCase()));
  const others = await (await mailStore()).publicKeys();
  const own = Object.values(await getSyncedKeys()).flatMap(({ key }) => (key ? [publicHalf(key)] : []));
  return {
    secret: await secretKeysOf(account.id),
    public: [...others, ...own]
      .filter((key) => key.emails.some((email) => recipients.has(email)))
      .map((key) => key.armored),
  };
}

// Resolves to false when the message went out but no copy could be filed in Sent. Nothing after the send may throw:
// the outbox would take it for a failed send and send the message again.
export async function deliver(account: Account, draft: Draft) {
  const raw = await core.sendMessage(await accountConfig(account), draft, await keyringFor(account, draft));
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

export async function saveDraft(account: Account, draft: Draft) {
  const drafts = await roleMailbox(account.id, 'drafts');
  if (!drafts) throw new Error(t('compose.errors.noDrafts'));
  const raw = await core.buildMessage(draft, await keyringFor(account, draft));
  await withSession(account.id, (s) => s.append(drafts, raw, { draft: true, seen: true }));
}
