import { useEffect } from 'react';
import { createStore, useStore } from 'zustand';

import { forgetToken } from '@/accounts/oauth';
import { accountConfig, accountExists, getAccount } from '@/accounts/store';
import { core, type Mailbox, type MailSession } from '@/core';
import { coreErrorKind } from '@/core/errors';
import { useAppActive } from '@/hooks/use-app-active';
import { isOnline, useOnline } from '@/utils/network';

import { isBlocked } from './blocked';
import { roleMailbox } from './mailboxes';
import { announceNewMail } from './new-mail';
import type { MailboxRef } from './refs';
import { mailStore } from './store';
import { invalidateMail, queryClient } from '@/utils/query-client';
import { withSession } from './session';
import { followMailbox, INBOX } from './view';

export const PAGE_SIZE = 50;
const IDLE_SECONDS = 120;
const MIN_BACKOFF = 2000;
const MAX_BACKOFF = 5 * 60_000;

const syncErrors = createStore<Record<string, unknown>>(() => ({}));

function setSyncError(accountId: string, error: unknown) {
  syncErrors.setState({ [accountId]: error });
}

function clearSyncError(accountId: string) {
  const { [accountId]: _cleared, ...rest } = syncErrors.getState();
  syncErrors.setState(rest, true);
}

export const useSyncErrors = () => useStore(syncErrors);

export async function roleMailboxOrCreate(account: string, role: 'archive' | 'junk') {
  const found = await roleMailbox(account, role);
  if (found) return found;
  const name = role === 'archive' ? 'Archive' : 'Junk';
  await withSession(account, (s) => s.createMailbox(name));
  await refreshMailboxes(account);
  return name;
}

// New mail from blocked senders goes on to Junk and is left out of what arrived.
export async function syncInbox(session: MailSession, account: string) {
  const store = await mailStore();
  const { arrived, uidValidity } = await store.syncMailbox(session, account, INBOX, PAGE_SIZE);
  const blocked = arrived.filter((message) => message.from.some((sender) => isBlocked(sender.email)));
  if (blocked.length === 0) return arrived;
  const uids = blocked.map((message) => message.uid);
  try {
    await session.moveMessages(INBOX, uidValidity, uids, await roleMailboxOrCreate(account, 'junk'));
    await store.removeMessages(uids.map((uid) => ({ account, mailbox: INBOX, uidValidity, uid })));
  } catch {
    // Left in the inbox, the mail still isn't announced, and the next sync no longer counts it as new.
  }
  return arrived.filter((message) => !blocked.includes(message));
}

async function syncWith(session: MailSession, box: MailboxRef) {
  const store = await mailStore();
  const arrived =
    box.mailbox === INBOX
      ? await syncInbox(session, box.account)
      : (await store.syncMailbox(session, box.account, box.mailbox, PAGE_SIZE)).arrived;
  // Removed while the server was answering: its data is being deleted, and this sync put some back.
  if (!accountExists(box.account)) return store.deleteAccount(box.account);
  invalidateMail();
  if (box.mailbox === INBOX) announceNewMail(box.account, arrived);
}

export const syncMailbox = (box: MailboxRef) => withSession(box.account, (session) => syncWith(session, box));

async function refreshMailboxes(accountId: string) {
  const mailboxes = await withSession(accountId, (s) => s.listMailboxes());
  if (!accountExists(accountId)) return;
  await (await mailStore()).saveMailboxes(accountId, mailboxes);
  queryClient.invalidateQueries({ queryKey: ['mailboxes', accountId] });
}

// `leaf` is the last part of the name as people read it; the server renames the folders under it too.
export async function renameFolder(account: string, folder: Mailbox, leaf: string) {
  const parent = folder.name.slice(0, folder.delimiter ? folder.name.lastIndexOf(folder.delimiter) + 1 : 0);
  const to = parent + core.mailboxImapName(leaf);
  await withSession(account, (s) => s.renameMailbox(folder.name, to));
  await (await mailStore()).renameMailbox(account, folder.name, to, folder.delimiter);
  followMailbox(account, (name) =>
    name === folder.name || (folder.delimiter && name.startsWith(folder.name + folder.delimiter))
      ? to + name.slice(folder.name.length)
      : name,
  );
  await refreshMailboxes(account);
  invalidateMail();
}

export async function deleteFolder(account: string, name: string) {
  await withSession(account, (s) => s.deleteMailbox(name));
  await (await mailStore()).forgetMailbox(account, name);
  followMailbox(account, (viewed) => (viewed === name ? INBOX : viewed));
  await refreshMailboxes(account);
  invalidateMail();
}

const backingOff = new Map<() => void, string>();

// Waits out a failed watcher's backoff, unless retrySync wakes it first.
function backOff(accountId: string, ms: number) {
  return new Promise<void>((resolve) => {
    const wake = () => {
      clearTimeout(timer);
      backingOff.delete(wake);
      resolve();
    };
    const timer = setTimeout(wake, ms);
    backingOff.set(wake, accountId);
  });
}

// Wakes the failed watchers of these accounts now, and resolves once one of them has failed again or recovered.
export function retrySync(accountIds: string[]) {
  const settled = new Promise<void>((resolve) => {
    const stop = syncErrors.subscribe((errors, previous) => {
      if (!accountIds.some((id) => errors[id] !== previous[id])) return;
      stop();
      resolve();
    });
  });
  for (const [wake, accountId] of backingOff) if (accountIds.includes(accountId)) wake();
  return settled;
}

// Syncs the mailbox and waits on IDLE for it, on its own connection, until stopped. The wait compares with
// the session's last sync, so the watched mailbox is synced on the watching session. IDLE can't be
// cancelled: a stop lands when the current wait returns, at most IDLE_SECONDS later.
function watchMailbox(box: MailboxRef) {
  let stopped = false;
  void (async () => {
    let backoff = MIN_BACKOFF;
    while (!stopped) {
      let watcher: MailSession | undefined;
      try {
        await refreshMailboxes(box.account);
        // Sent holds your replies, which join the conversations they answer.
        const sent = await roleMailbox(box.account, 'sent');
        for (const other of [INBOX, sent]) {
          if (other && other !== box.mailbox) await syncMailbox({ account: box.account, mailbox: other });
        }
        watcher = await core.connect(await accountConfig(getAccount(box.account)));
        while (!stopped) {
          await syncWith(watcher, box);
          clearSyncError(box.account);
          backoff = MIN_BACKOFF;
          await watcher.waitForChanges(box.mailbox, IDLE_SECONDS);
        }
      } catch (error) {
        if (stopped) return;
        // Going offline is not a sync failure: the effect below starts a new watcher once the device is back.
        if (!isOnline()) return;
        if (coreErrorKind(error) === 'auth') forgetToken(box.account);
        setSyncError(box.account, error);
        await backOff(box.account, backoff);
        backoff = Math.min(backoff * 2, MAX_BACKOFF);
      } finally {
        await watcher?.logout().catch(() => {});
      }
    }
  })();
  return () => {
    stopped = true;
  };
}

export function useWatchMailbox(account: string, mailbox: string) {
  const active = useAppActive();
  const online = useOnline();
  useEffect(() => {
    if (active && online) return watchMailbox({ account, mailbox });
  }, [account, mailbox, active, online]);
}
