import { router } from 'expo-router';
import { useEffect } from 'react';

import { getAccount, useAccounts, type Account } from '@/accounts/store';
import type { Draft, DraftRef, MailSession } from '@/core';
import { secretKeysOf } from '@/encryption/keys';
import { useAppActive } from '@/hooks/use-app-active';
import { t } from '@/i18n';
import { useOnline } from '@/utils/network';
import { invalidateMail } from '@/utils/query-client';

import { emptyRecipients } from './address';
import { draftAttachment, removeLocalDraft, writeLocalDraft } from './local-drafts';
import { roleMailbox } from './mailboxes';
import { claimKeyword, flushOutbox } from './outbox';
import { encryptionPlan, saveDraft } from './send';
import { withSession } from './session';
import { mailStore } from './store';
import { syncMailbox } from './sync';

// Drafts is checked this often for messages scheduled on other devices.
const RECHECK = 5 * 60_000;
// A message just due that another device claimed is tried again after this.
const RETRY = 60_000;
// Devices waking for the same message spread over this, so they rarely claim it at the same moment.
const SPREAD = 10_000;

// What the composer does with the time the Send later sheet picks.
let picking: ((sendAt: number) => void) | undefined;

export function askSendTime(pick: (sendAt: number) => void) {
  picking = pick;
  router.push('/send-later');
}

export function pickSendTime(sendAt: number) {
  const pick = picking;
  picking = undefined;
  router.back();
  pick?.(sendAt);
}

// Waits in Drafts until one of your devices sends it, once `sendAt` (Unix seconds) has come.
export async function scheduleMessage(account: Account, draft: Draft, sendAt: number) {
  const drafts = await saveDraft(account, draft, sendAt);
  // The list and the sender learn of it now; otherwise the next check of Drafts does.
  await syncMailbox({ account: account.id, mailbox: drafts }).catch(() => {});
}

const sameDraft = (a: DraftRef, b: DraftRef) => a.mailbox === b.mailbox && a.uidValidity === b.uidValidity && a.uid === b.uid;

// One claim at a time on this device, so a check and Send now never queue the same draft twice.
let claiming: Promise<unknown> = Promise.resolve();

function serially<T>(run: () => Promise<T>) {
  const next = claiming.then(run);
  claiming = next.catch(() => {});
  return next;
}

// Opens the draft and checks this device can send it: an encrypted one needs every recipient's key here.
async function openSendable(s: MailSession, account: string, ref: DraftRef) {
  const draft = await s.openDraft(ref, { secret: await secretKeysOf(account), public: [] });
  if (draft.encrypt) {
    const recipients = [...draft.to, ...draft.cc, ...draft.bcc].map((a) => a.email);
    const { lacking } = await encryptionPlan(getAccount(account), recipients, false);
    if (lacking === undefined || lacking.length) {
      throw new Error(t('compose.encryption.keyless', { list: (lacking ?? recipients).join(', ') }));
    }
  }
  return draft;
}

// Queues the draft in the outbox once this device holds it. A device that can't send it leaves it to another;
// `takeOver` removes other devices' claims, for the user sending it themselves.
const claim = (account: string, ref: DraftRef, takeOver: boolean) =>
  serially(async () => {
    const store = await mailStore();
    if ((await store.queuedMessages()).some(({ claim }) => claim && sameDraft(claim, ref))) return 'held';
    return withSession(account, async (s) => {
      const draft = await openSendable(s, account, ref);
      const claimed = await s.claimDraft(ref, claimKeyword(), takeOver);
      if (claimed !== 'held') return claimed;
      try {
        await store.enqueue(account, draft, null, ref);
      } catch (error) {
        await s.releaseDraft(ref, claimKeyword());
        throw error;
      }
      return claimed;
    });
  });

const notHeld = (claimed: 'taken' | 'gone') =>
  new Error(claimed === 'taken' ? t('mail.scheduled.taken') : t('mail.scheduled.gone'));

export async function sendScheduledNow(account: string, ref: DraftRef) {
  const claimed = await claim(account, ref, true);
  if (claimed !== 'held') throw notHeld(claimed);
  invalidateMail();
  await flushOutbox();
}

// Takes the message out of Drafts, no longer to be sent later, for the composer of the slot returned. It is kept
// on this device before it leaves Drafts.
export async function editScheduled(account: string, ref: DraftRef) {
  const slot = `scheduled/${account}/${ref.mailbox}/${ref.uid}`;
  const keyring = { secret: await secretKeysOf(account), public: [] };
  await serially(() =>
    withSession(account, async (s) => {
      const draft = await s.openDraft(ref, keyring);
      const claimed = await s.claimDraft(ref, claimKeyword(), true);
      if (claimed !== 'held') throw notHeld(claimed);
      writeLocalDraft(slot, {
        account,
        from: draft.from,
        to: emptyRecipients(draft.to),
        cc: emptyRecipients(draft.cc),
        bcc: emptyRecipients(draft.bcc),
        subject: draft.subject,
        ...(draft.html ? { html: draft.html } : { text: draft.text }),
        encrypt: draft.encrypt,
        inReplyTo: draft.inReplyTo,
        references: draft.references,
      });
      await (await mailStore()).setDraftAttachments(
        slot,
        draft.attachments.map(({ filename, mimeType, data }) => draftAttachment(filename, mimeType, data)),
      );
      const taken = await s.takeDraft(ref, claimKeyword());
      if (taken !== 'held') {
        await removeLocalDraft(slot);
        throw notHeld(taken);
      }
    }),
  );
  invalidateMail();
  return slot;
}

// Sends what is due in each account's Drafts, then sleeps until the next one is, or until the next check.
// A failure waits for the next check; the reader offers Send now on a message past due.
export function useSendLater() {
  const accounts = useAccounts();
  const active = useAppActive();
  const online = useOnline();
  useEffect(() => {
    if (!active || !online) return;
    let stopped = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const check = async () => {
      let next = Date.now() + RECHECK;
      let queued = false;
      for (const account of accounts) {
        try {
          const drafts = await roleMailbox(account.id, 'drafts');
          if (!drafts) continue;
          await syncMailbox({ account: account.id, mailbox: drafts });
          const now = Date.now() / 1000;
          for (const { draft, sendAt } of await (await mailStore()).scheduledDrafts(account.id, drafts)) {
            if (sendAt > now) {
              next = Math.min(next, sendAt * 1000);
              break;
            }
            const claimed = await claim(account.id, draft, false).catch(() => undefined);
            if (claimed === 'held') queued = true;
            // Just due, another device may have claimed it at the same moment; one due long ago waits for the
            // next check, or for the user.
            else if (sendAt * 1000 > Date.now() - RECHECK) next = Math.min(next, Date.now() + RETRY);
          }
        } catch {
          // Offline or signed out: the next check tries again.
        }
      }
      if (queued) {
        invalidateMail();
        void flushOutbox();
      }
      if (!stopped) timer = setTimeout(() => void check(), Math.max(next - Date.now(), 0) + Math.random() * SPREAD);
    };
    void check();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }, [accounts, active, online]);
}
