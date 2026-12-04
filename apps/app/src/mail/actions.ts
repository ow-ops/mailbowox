import { useMutation } from '@tanstack/react-query';

import { getAccount } from '@/accounts/store';
import type { MailSession } from '@/core';
import { t } from '@/i18n';
import { usePref } from '@/prefs/store';
import { confirmAction } from '@/utils/dialog';
import { showError, showToast } from '@/utils/toast';

import type { Conversation, MailboxGeneration, MailItem } from './refs';
import { explainError } from '@/core/errors';
import { mailboxLabel, roleMailbox } from './mailboxes';
import { invalidateMail } from '@/utils/query-client';
import { useRoleMailbox } from './queries';
import { seenChange } from './selection';
import { withSession } from './session';
import { mailStore } from './store';
import { block, unblock } from './blocked';
import { ownAddresses } from './filters';
import { roleMailboxOrCreate } from './sync';
import { INBOX } from './view';

type FlagChange = { items: MailItem[]; flag: 'seen' | 'flagged'; value: boolean };

type Group = MailboxGeneration & { items: MailItem[] };

function byMailbox(items: MailItem[]) {
  const groups = new Map<string, Group>();
  for (const item of items) {
    const { account, mailbox, uidValidity } = item;
    const key = JSON.stringify([account, mailbox, uidValidity]);
    const group = groups.get(key) ?? { account, mailbox, uidValidity, items: [] };
    group.items.push(item);
    groups.set(key, group);
  }
  return [...groups.values()];
}

async function perMailbox(
  items: MailItem[],
  run: (session: MailSession, mailbox: string, uidValidity: number, uids: number[]) => Promise<void>,
) {
  for (const group of byMailbox(items)) {
    await withSession(group.account, (s) => run(s, group.mailbox, group.uidValidity, group.items.map((item) => item.uid)));
  }
}

// Local changes land in sqlite before the server call; a failure puts the messages back as they were.
export function useSetFlag() {
  return useMutation({
    mutationFn: ({ items, flag, value }: FlagChange) =>
      perMailbox(items, (s, mailbox, uidValidity, uids) =>
        s.setFlags(mailbox, uidValidity, uids, value ? { [flag]: true } : {}, value ? {} : { [flag]: true }),
      ),
    onMutate: async ({ items, flag, value }) => {
      await (await mailStore()).putMessages(
        items.map((item) => ({ ...item, summary: { ...item.summary, flags: { ...item.summary.flags, [flag]: value } } })),
      );
      invalidateMail();
    },
    onError: async (_error, { items }) => {
      await (await mailStore()).putMessages(items);
      invalidateMail();
    },
  });
}

// Archive, Junk and Trash resolve per account. Archive and Junk are created when missing; without Trash, or from
// Trash itself, deleting is for good.
export type Destination = 'archive' | 'junk' | 'trash' | { mailbox: string };

async function resolve(destination: Destination, { account, mailbox }: Group) {
  if (typeof destination === 'object') return destination.mailbox;
  if (destination !== 'trash') return roleMailboxOrCreate(account, destination);
  const found = await roleMailbox(account, destination);
  return found && found !== mailbox ? found : null;
}

// Whether deleting any of the items would be for good, so it needs confirming first.
async function deletesForGood(items: MailItem[]) {
  const groups = byMailbox(items);
  const trash = await Promise.all(groups.map((group) => roleMailbox(group.account, 'trash')));
  return groups.some((group, i) => !trash[i] || trash[i] === group.mailbox);
}

type Moved = Group & { destination: string; copied: Awaited<ReturnType<MailSession['moveMessages']>> };

async function moveAll(items: MailItem[], destination: Destination) {
  const moved: Moved[] = [];
  for (const group of byMailbox(items)) {
    const target = await resolve(destination, group);
    const uids = group.items.map((item) => item.uid);
    await withSession(group.account, async (s) => {
      if (target === null) return s.deleteMessages(group.mailbox, group.uidValidity, uids);
      const copied = await s.moveMessages(group.mailbox, group.uidValidity, uids, target);
      moved.push({ ...group, destination: target, copied });
    });
  }
  return moved;
}

// The moved messages get new UIDs both ways, so they come back under the UIDs the server reports.
async function moveBack(moved: Moved[]) {
  for (const { account, mailbox, destination, items, copied } of moved) {
    if (!copied) continue;
    const back = await withSession(account, (s) => s.moveMessages(destination, copied.uidValidity, copied.uids, mailbox));
    if (!back) continue;
    await (await mailStore()).putMessages(
      back.uids.map((uid, i) => ({ ...items[i], uid, uidValidity: back.uidValidity, summary: { ...items[i].summary, uid } })),
    );
  }
  invalidateMail();
}

const undoable = (moved: Moved[]) =>
  moved.length > 0 && moved.every(({ items, copied }) => copied?.uids.length === items.length);

async function movedLabel(destination: Destination, account: string) {
  if (destination === 'archive') return t('mail.actions.archived');
  if (destination === 'junk') return t('mail.actions.junked');
  if (destination === 'trash') return t('mail.actions.trashed');
  const mailbox = (await (await mailStore()).mailboxes(account)).find((m) => m.name === destination.mailbox);
  return t('mail.actions.moved', { mailbox: mailbox ? mailboxLabel(mailbox) : destination.mailbox });
}

type Move = {
  items: MailItem[];
  destination: Destination;
  // In place of the toast saying where the messages went, and what undoing it also takes back.
  label?: string;
  undo?: () => void;
};

export function useMoveMessages() {
  return useMutation({
    mutationFn: ({ items, destination }: Move) => moveAll(items, destination),
    onMutate: async ({ items }) => {
      await (await mailStore()).removeMessages(items);
      invalidateMail();
    },
    onSuccess: async (moved, { destination, label, undo }) => {
      if (!undoable(moved)) return;
      showToast(label ?? (await movedLabel(destination, moved[0].account)), {
        label: t('mail.actions.undo'),
        onClick: () => {
          undo?.();
          void moveBack(moved).catch((error: unknown) => showError(t('mail.actions.undoFailed'), explainError(error).summary));
        },
      });
    },
    onError: async (_error, { items }) => {
      await (await mailStore()).putMessages(items);
      invalidateMail();
    },
  });
}

// What a row, the reader and the selection bar do to a set of conversations. Moves take each conversation's
// messages in the listed mailbox, so replies stay in Sent (see seenChange for read). Screens showing a
// message close when it leaves, so moves need no callback.
export function useBulkActions() {
  const setFlag = useSetFlag();
  const move = useMoveMessages();

  // `then` runs once the delete goes ahead, which a cancelled confirmation stops.
  const remove = async (items: MailItem[], then?: () => void) => {
    const go = () => {
      move.mutate({ items, destination: 'trash' });
      then?.();
    };
    if (await deletesForGood(items)) confirmAction(t('mail.actions.deleteForever', { count: items.length }), t('mail.actions.delete'), go);
    else go();
  };

  return {
    archive: (conversations: Conversation[]) =>
      move.mutate({ items: conversations.flatMap((c) => c.inView), destination: 'archive' }),
    remove: (conversations: Conversation[], then?: () => void) =>
      void remove(
        conversations.flatMap((c) => c.inView),
        then,
      ),
    toggleSeen: (conversations: Conversation[]) => setFlag.mutate({ ...seenChange(conversations), flag: 'seen' }),
    reportSpam: (conversations: Conversation[]) =>
      move.mutate({ items: conversations.flatMap((c) => c.inView), destination: 'junk' }),
    // Their senders are unblocked too, or the next sync would take the mail back to Junk.
    notSpam: (conversations: Conversation[]) => {
      const items = conversations.flatMap((c) => c.inView);
      unblock(items.flatMap((item) => item.summary.from.map((sender) => sender.email)));
      move.mutate({ items, destination: { mailbox: INBOX } });
    },
    block: (conversation: Conversation, email: string) => {
      block(email);
      move.mutate({
        items: conversation.inView,
        destination: 'junk',
        label: t('mail.actions.blocked', { email }),
        undo: () => unblock([email]),
      });
    },
  };
}

// Marking read and unflagging reach the whole conversation, so its row loses the state; marking unread and
// flagging stay in the listed mailbox.
export function useMessageActions(conversation: Conversation) {
  const { latest, messages, inView } = conversation;
  const archive = useRoleMailbox(latest.account, 'archive');
  const inJunk = useRoleMailbox(latest.account, 'junk') === latest.mailbox;
  const sender = latest.summary.from[0]?.email;
  const blocked = usePref('blockedSenders');
  const own = ownAddresses(getAccount(latest.account)).map((email) => email.toLowerCase());
  const blockable = !!sender && !inJunk && ![...blocked, ...own].includes(sender.toLowerCase());
  const bulk = useBulkActions();
  const setFlag = useSetFlag();
  const flagged = messages.filter((m) => m.summary.flags.flagged);

  return {
    archive: archive === latest.mailbox ? undefined : () => bulk.archive([conversation]),
    remove: () => bulk.remove([conversation]),
    toggleSeen: () => bulk.toggleSeen([conversation]),
    inJunk,
    spam: () => (inJunk ? bulk.notSpam : bulk.reportSpam)([conversation]),
    block: sender && blockable ? () => bulk.block(conversation, sender) : undefined,
    toggleFlagged: () =>
      setFlag.mutate(
        flagged.length
          ? { items: flagged, flag: 'flagged', value: false }
          : { items: inView, flag: 'flagged', value: true },
      ),
  };
}
