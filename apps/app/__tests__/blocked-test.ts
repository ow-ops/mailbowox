import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react-native';
import { createElement, type ReactNode } from 'react';

import { useBulkActions } from '@/mail/actions';
import { block, isBlocked } from '@/mail/blocked';
import { syncInbox } from '@/mail/sync';
import { getPrefs, setPref } from '@/prefs/store';
import { showToast } from '@/utils/toast';
import type { Conversation, MailSession, MessageSummary } from '@/core';

const mockKv = new Map<string, string>();
const mockStore = { syncMailbox: jest.fn(), removeMessages: jest.fn(), putMessages: jest.fn() };
const mockSession = { moveMessages: jest.fn(), createMailbox: jest.fn(), listMailboxes: jest.fn(async () => []) };

jest.mock('expo-router', () => jest.requireActual('../jest/expo-router'));
jest.mock('@/utils/kv', () => ({
  readItem: (key: string) => mockKv.get(key) ?? null,
  writeItem: (key: string, value: string) => mockKv.set(key, value),
}));
jest.mock('@/mail/store', () => ({ mailStore: async () => mockStore }));
jest.mock('@/mail/session', () => ({ withSession: (_account: string, run: (s: unknown) => unknown) => run(mockSession) }));
jest.mock('@/mail/mailboxes', () => ({
  roleMailbox: async (_account: string, role: string) => ({ junk: 'Junk', trash: 'Trash' })[role],
  mailboxLabel: ({ name }: { name: string }) => name,
}));
jest.mock('@/accounts/store', () => ({ accountExists: () => true, getAccount: () => ({ email: 'me@example.org' }) }));
jest.mock('@/utils/toast', () => ({ showToast: jest.fn(), showError: jest.fn() }));
jest.mock('@/utils/query-client', () => ({ invalidateMail: jest.fn(), queryClient: { invalidateQueries: jest.fn() } }));
jest.mock('@/core', () => ({ core: {} }));
jest.mock('@/i18n', () => ({ t: (key: string, options?: { email?: string }) => (options?.email ? `${key} ${options.email}` : key) }));

const summary = (uid: number, email: string) => ({ uid, from: [{ email }], flags: {} }) as unknown as MessageSummary;

function conversation(uid: number, email: string, mailbox = 'INBOX'): Conversation {
  const item = { account: 'a', mailbox, uidValidity: 7, uid, summary: summary(uid, email), thread: 't' };
  return { latest: item, messages: [item], inView: [item] } as unknown as Conversation;
}

beforeEach(() => {
  jest.clearAllMocks();
  setPref('blockedSenders', []);
  mockSession.moveMessages.mockResolvedValue({ uidValidity: 9, uids: [50] });
});

describe('a blocked sender', () => {
  it('is matched whatever the case of the address', () => {
    block('Spam@Example.org');
    expect(isBlocked('spam@example.ORG')).toBe(true);
    expect(getPrefs().blockedSenders).toEqual(['spam@example.org']);
  });

  it('has its new mail moved to Junk and left unannounced', async () => {
    block('spam@example.org');
    const kept = summary(2, 'bob@example.org');
    mockStore.syncMailbox.mockResolvedValue({ arrived: [summary(1, 'spam@example.org'), kept], uidValidity: 7 });

    const arrived = await syncInbox(mockSession as unknown as MailSession, 'a');

    expect(arrived).toEqual([kept]);
    expect(mockSession.moveMessages).toHaveBeenCalledWith('INBOX', 7, [1], 'Junk');
    expect(mockStore.removeMessages).toHaveBeenCalledWith([{ account: 'a', mailbox: 'INBOX', uidValidity: 7, uid: 1 }]);
  });

  it('stays unannounced when the move fails', async () => {
    block('spam@example.org');
    mockStore.syncMailbox.mockResolvedValue({ arrived: [summary(1, 'spam@example.org')], uidValidity: 7 });
    mockSession.moveMessages.mockRejectedValue(new Error('gone'));

    expect(await syncInbox(mockSession as unknown as MailSession, 'a')).toEqual([]);
    expect(mockStore.removeMessages).not.toHaveBeenCalled();
  });
});

describe('the spam actions', () => {
  const wrapper = ({ children }: { children: ReactNode }) =>
    createElement(QueryClientProvider, { client: new QueryClient({ defaultOptions: { mutations: { gcTime: Infinity } } }) }, children);

  it('block the sender and move the conversation to Junk, and undo both', async () => {
    const { result } = await renderHook(() => useBulkActions(), { wrapper });

    await act(async () => result.current.block(conversation(1, 'spam@example.org'), 'spam@example.org'));
    await waitFor(() => expect(showToast).toHaveBeenCalled());

    expect(isBlocked('spam@example.org')).toBe(true);
    expect(mockSession.moveMessages).toHaveBeenCalledWith('INBOX', 7, [1], 'Junk');
    const [label, undo] = jest.mocked(showToast).mock.calls[0];
    expect(label).toBe('mail.actions.blocked spam@example.org');
    await act(async () => undo?.onClick());
    expect(isBlocked('spam@example.org')).toBe(false);
  });

  it('take mail out of Junk and unblock its sender, so the next sync leaves it in the inbox', async () => {
    block('bob@example.org');
    const { result } = await renderHook(() => useBulkActions(), { wrapper });

    await act(async () => result.current.notSpam([conversation(3, 'bob@example.org', 'Junk')]));

    expect(isBlocked('bob@example.org')).toBe(false);
    await waitFor(() => expect(mockSession.moveMessages).toHaveBeenCalledWith('Junk', 7, [3], 'INBOX'));
  });
});
