import { act, fireEvent, renderHook, screen } from '@testing-library/react-native';

import { MailboxList } from '@/components/mailbox-list';
import type { Mailbox } from '@/core';
import { deleteFolder, renameFolder } from '@/mail/sync';
import { setMailView, useMailView } from '@/mail/view';
import { ask, type Choice } from '@/utils/dialog';
import { renderWithQueries } from '../jest/render';

const mockAccount = { id: 'a', email: 'me@example.org', imap: { host: 'imap.example.org' } };
const mockSession = { renameMailbox: jest.fn(), deleteMailbox: jest.fn(), listMailboxes: jest.fn(async () => []) };
const mockStore = { renameMailbox: jest.fn(), forgetMailbox: jest.fn(), saveMailboxes: jest.fn() };

const folder = (name: string, role?: Mailbox['role']): Mailbox => ({ name, role, selectable: true, delimiter: '/' });
const mockMailboxes = [folder('INBOX', 'inbox'), folder('Sent', 'sent'), folder('Work'), folder('Work/2026')];

jest.mock('expo-router', () => jest.requireActual('../jest/expo-router'));
jest.mock('@/accounts/store', () => ({
  accountExists: () => true,
  getAccount: () => mockAccount,
  useAccounts: () => [mockAccount],
}));
jest.mock('@/mail/queries', () => ({
  useMailboxes: () => ({ data: { mailboxes: mockMailboxes, unread: {} } }),
  useUnreadCount: () => 0,
}));
jest.mock('@/mail/session', () => ({ withSession: (_account: string, run: (s: unknown) => unknown) => run(mockSession) }));
jest.mock('@/mail/store', () => ({ mailStore: async () => mockStore }));
jest.mock('@/utils/dialog', () => ({ ask: jest.fn(), confirmAction: jest.fn() }));
jest.mock('@/utils/query-client', () => ({ invalidateMail: jest.fn(), queryClient: { invalidateQueries: jest.fn() } }));
jest.mock('@/core', () => ({
  core: {
    mailboxDisplayName: (name: string) => name,
    mailboxImapName: (name: string) => name.replace('ç', '&AOc-'),
    oauthProvider: () => undefined,
  },
}));

const offered = async (label: string) => {
  jest.mocked(ask).mockClear();
  await fireEvent(screen.getByLabelText(label), 'longPress');
  const choices: Choice[] = jest.mocked(ask).mock.calls[0]?.[1] ?? [];
  return choices.map((choice) => choice.label);
};

beforeEach(() => {
  jest.clearAllMocks();
  setMailView({ kind: 'mailbox', account: 'a', mailbox: 'INBOX' });
});

it('offers rename and delete for the folders of your own, and no delete for one with folders under it', async () => {
  await renderWithQueries(<MailboxList current={null} onSelect={jest.fn()} />);

  expect(await offered('Sent')).toEqual([]);
  expect(await offered('Work')).toEqual(['Rename', 'Cancel']);
  expect(await offered('2026')).toEqual(['Rename', 'Delete', 'Cancel']);
});

it('renames the last part of the name in IMAP form, and the view of a folder under it follows', async () => {
  const shown = await renderHook(() => useMailView());
  await act(async () => setMailView({ kind: 'mailbox', account: 'a', mailbox: 'Work/2026' }));

  await act(() => renameFolder('a', folder('Work'), 'Reçus'));

  expect(mockSession.renameMailbox).toHaveBeenCalledWith('Work', 'Re&AOc-us');
  expect(mockStore.renameMailbox).toHaveBeenCalledWith('a', 'Work', 'Re&AOc-us', '/');
  expect(shown.result.current).toEqual({ kind: 'mailbox', account: 'a', mailbox: 'Re&AOc-us/2026' });

  await act(() => renameFolder('a', folder('Re&AOc-us/2026'), '2027'));
  expect(mockSession.renameMailbox).toHaveBeenLastCalledWith('Re&AOc-us/2026', 'Re&AOc-us/2027');
});

it('shows the inbox in place of a deleted folder, and leaves everything as it was when the server refuses', async () => {
  const shown = await renderHook(() => useMailView());
  await act(async () => setMailView({ kind: 'mailbox', account: 'a', mailbox: 'Work/2026' }));
  mockSession.deleteMailbox.mockRejectedValueOnce(new Error('in use'));

  await expect(deleteFolder('a', 'Work/2026')).rejects.toThrow('in use');
  expect(mockStore.forgetMailbox).not.toHaveBeenCalled();
  expect(shown.result.current).toEqual({ kind: 'mailbox', account: 'a', mailbox: 'Work/2026' });

  await act(() => deleteFolder('a', 'Work/2026'));
  expect(mockStore.forgetMailbox).toHaveBeenCalledWith('a', 'Work/2026');
  expect(shown.result.current).toEqual({ kind: 'mailbox', account: 'a', mailbox: 'INBOX' });
});
