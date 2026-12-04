import { announceNewMail, setNotifyNewMail } from '@/mail/new-mail';
import type { MessageSummary } from '@/core';

const mockInvoke = jest.fn(async (..._args: unknown[]) => undefined);
const mockStore = new Map<string, string>();
const imap = { host: 'imap.example.org', port: 993, security: 'tls' };

jest.mock('@/utils/desktop', () => ({ invoke: (...args: unknown[]) => mockInvoke(...args) }));
jest.mock('@/utils/kv', () => ({
  readItem: (key: string) => mockStore.get(key) ?? null,
  writeItem: (key: string, value: string) => mockStore.set(key, value),
  removeItem: (key: string) => mockStore.delete(key),
}));
jest.mock('@/i18n', () => ({ t: (key: string) => key }));
jest.mock('expo-router', () => ({ router: { navigate: jest.fn() } }));
const mockRenewsAt = jest.fn((_id: string): number | undefined => undefined);
jest.mock('@/accounts/oauth', () => ({ renewsAt: (id: string) => mockRenewsAt(id) }));
let mockToken = 'token-1';
let mockRefusal: Error | null = null;
jest.mock('@/accounts/store', () => {
  const imap = { host: 'imap.example.org', port: 993, security: 'tls' };
  const accounts = [
    { id: 'a1', email: 'alice@example.org', username: 'alice', imap },
    { id: 'a2', email: 'bob@example.org', username: 'bob', imap },
    { id: 'a3', email: 'carol@outlook.com', username: 'carol', imap, oauth: 'microsoft' },
  ];
  return {
    getAccounts: () => accounts,
    getAccount: (id: string) => accounts.find((account) => account.id === id),
    accountConfig: async (account: { id: string; username: string; imap: unknown; oauth?: string }) => {
      if (account.id === 'a2') throw new Error('missing password');
      if (account.oauth && mockRefusal) throw mockRefusal;
      const credentials = account.oauth
        ? { username: account.username, password: mockToken, method: 'xoauth2' }
        : { username: account.username, password: 'pw', method: 'password' };
      return { imap: account.imap, credentials };
    },
  };
});

const requestPermission = jest.fn();
const shown = jest.fn();
Object.assign(globalThis, { Notification: Object.assign(shown, { requestPermission, permission: 'granted' }) });

beforeEach(() => {
  mockStore.clear();
  mockInvoke.mockClear();
  shown.mockClear();
});

describe('notifications in the desktop shell', () => {
  it('hands an OAuth account over again with a new access token when the old one is due for renewal', async () => {
    jest.useFakeTimers({ now: 0 });
    mockRenewsAt.mockReturnValue(60_000);
    await setNotifyNewMail('a3', true);
    expect(mockInvoke).toHaveBeenLastCalledWith('watch_inboxes', {
      blockedSenders: [],
      accounts: [{ id: 'a3', imap, username: 'carol', password: 'token-1', method: 'xoauth2' }],
    });

    mockToken = 'token-2';
    mockRenewsAt.mockReturnValue(120_000);
    await jest.advanceTimersByTimeAsync(60_000);
    expect(mockInvoke).toHaveBeenLastCalledWith('watch_inboxes', {
      blockedSenders: [],
      accounts: [{ id: 'a3', imap, username: 'carol', password: 'token-2', method: 'xoauth2' }],
    });

    await setNotifyNewMail('a3', false);
    jest.useRealTimers();
    mockRenewsAt.mockReturnValue(undefined);
  });

  it('tries an OAuth account again a minute after its token could not be had, unless it must sign in again', async () => {
    jest.useFakeTimers({ now: 0 });
    mockRefusal = new Error('offline');
    await setNotifyNewMail('a3', true);
    expect(mockInvoke).toHaveBeenLastCalledWith('watch_inboxes', {
      blockedSenders: [], accounts: [] });

    mockRefusal = Object.assign(new Error('expired'), { tag: 'SignIn' });
    await jest.advanceTimersByTimeAsync(60_000);
    expect(mockInvoke).toHaveBeenCalledTimes(2);
    await jest.advanceTimersByTimeAsync(600_000);
    expect(mockInvoke).toHaveBeenCalledTimes(2);

    mockRefusal = null;
    await setNotifyNewMail('a3', false);
    jest.useRealTimers();
  });

  it('hands the shell each account that shows new mail, with its password, and asks no permission', async () => {
    await setNotifyNewMail('a1', true);

    expect(requestPermission).not.toHaveBeenCalled();
    expect(mockInvoke).toHaveBeenLastCalledWith('watch_inboxes', {
      blockedSenders: [],
      accounts: [{ id: 'a1', imap, username: 'alice', password: 'pw', method: 'password' }],
    });

    await setNotifyNewMail('a1', false);
    expect(mockInvoke).toHaveBeenLastCalledWith('watch_inboxes', {
      blockedSenders: [], accounts: [] });
  });

  it('leaves out an account whose password is missing', async () => {
    await setNotifyNewMail('a1', true);
    await setNotifyNewMail('a2', true);

    expect(mockInvoke).toHaveBeenLastCalledWith('watch_inboxes', {
      blockedSenders: [],
      accounts: [{ id: 'a1', imap, username: 'alice', password: 'pw', method: 'password' }],
    });
  });

  it('leaves new mail to the shell instead of the browser', async () => {
    await setNotifyNewMail('a1', true);
    jest.spyOn(document, 'hasFocus').mockReturnValue(false);

    announceNewMail('a1', [{ uid: 5, subject: 'Lunch?', from: [{ email: 'bob@example.org' }] } as MessageSummary]);

    expect(shown).not.toHaveBeenCalled();
  });
});
