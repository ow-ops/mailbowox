import { renderHook, waitFor } from '@testing-library/react-native';

import { core, type Draft } from '@/core';
import { readLocalDraft } from '@/mail/local-drafts';
import { encryptionPlan } from '@/mail/send';
import { flushOutbox } from '@/mail/outbox';
import { editScheduled, scheduleMessage, sendScheduledNow, useSendLater } from '@/mail/send-later';
import { syncMailbox } from '@/mail/sync';
import { store } from '../jest/mail-store';

const mockAccount = { id: 'a', email: 'me@example.com' };
const mockSession = {
  canSchedule: jest.fn(),
  append: jest.fn(),
  openDraft: jest.fn(),
  claimDraft: jest.fn(),
  takeDraft: jest.fn(),
  releaseDraft: jest.fn(),
};

jest.mock('expo-router', () => jest.requireActual('../jest/expo-router'));
jest.mock('@/mail/store', () => jest.requireActual('../jest/mail-store'));
jest.mock('@/mail/session', () => ({ withSession: (_account: string, run: (s: unknown) => unknown) => run(mockSession) }));
jest.mock('@/mail/send', () => ({ ...jest.requireActual('@/mail/send'), encryptionPlan: jest.fn() }));
jest.mock('@/mail/mailboxes', () => ({ roleMailbox: async () => 'Drafts' }));
jest.mock('@/mail/sync', () => ({ syncMailbox: jest.fn(async () => {}), useSyncErrors: () => ({}) }));
jest.mock('@/mail/outbox', () => ({ ...jest.requireActual('@/mail/outbox'), flushOutbox: jest.fn(async () => {}) }));
jest.mock('@/accounts/store', () => ({ useAccounts: () => [mockAccount], getAccount: () => mockAccount }));
jest.mock('@/encryption/keys', () => ({ secretKeysOf: async () => ['own secret'] }));
jest.mock('@/core', () => ({ core: { buildMessage: jest.fn() } }));
jest.mock('@/hooks/use-app-active', () => ({ useAppActive: () => true }));
jest.mock('@/utils/network', () => ({ isOnline: () => true, useOnline: () => true }));
jest.mock('@/utils/query-client', () => ({ invalidateMail: jest.fn() }));
jest.mock('@/utils/kv', () => {
  const items = new Map<string, string>();
  return { readItem: (key: string) => items.get(key) ?? null, writeItem: (key: string, value: string) => void items.set(key, value) };
});

const draft: Draft = {
  from: { email: 'me@example.com' },
  to: [{ email: 'you@example.com' }],
  cc: [],
  bcc: [{ email: 'hidden@example.com' }],
  subject: 'Plans',
  text: 'Friday',
  html: '<p>Friday</p>',
  inReplyTo: 'first@example.com',
  references: ['first@example.com'],
  encrypt: false,
  attachments: [{ filename: 'map.pdf', mimeType: 'application/pdf', data: new Uint8Array([1, 2]).buffer }],
};
const ref = { mailbox: 'Drafts', uidValidity: 7, uid: 3 };
const keyword = expect.stringMatching(/^\$mbxsend-[0-9a-f]{16}$/);
const scheduledDrafts = jest.fn();

beforeEach(async () => {
  jest.clearAllMocks();
  for (const { id } of await store.queuedMessages()) await store.removeQueued(id);
  Object.assign(store, { scheduledDrafts });
  mockSession.openDraft.mockResolvedValue(draft);
});

describe('scheduleMessage', () => {
  it('saves the message in Drafts with its send time, and syncs Drafts', async () => {
    const raw = new ArrayBuffer(1);
    jest.mocked(core.buildMessage).mockResolvedValue(raw);
    mockSession.canSchedule.mockResolvedValue(true);

    await scheduleMessage(mockAccount as never, draft, 1_900_000_000);

    expect(core.buildMessage).toHaveBeenCalledWith(draft, { secret: ['own secret'], public: [] }, 1_900_000_000);
    expect(mockSession.append).toHaveBeenCalledWith('Drafts', raw, { draft: true, seen: true });
    expect(syncMailbox).toHaveBeenCalledWith({ account: 'a', mailbox: 'Drafts' });
  });

  it('refuses a server that cannot keep the claims of your devices', async () => {
    jest.mocked(core.buildMessage).mockResolvedValue(new ArrayBuffer(1));
    mockSession.canSchedule.mockResolvedValue(false);

    await expect(scheduleMessage(mockAccount as never, draft, 1_900_000_000)).rejects.toThrow(
      "This account's server can't keep messages to send later.",
    );
    expect(mockSession.append).not.toHaveBeenCalled();
  });
});

describe('sendScheduledNow', () => {
  it('takes the draft over and queues it with its claim', async () => {
    mockSession.claimDraft.mockResolvedValue('held');

    await sendScheduledNow('a', ref);

    expect(mockSession.openDraft).toHaveBeenCalledWith(ref, { secret: ['own secret'], public: [] });
    expect(mockSession.claimDraft).toHaveBeenCalledWith(ref, keyword, true);
    const [queued] = await store.queuedMessages();
    expect(queued).toMatchObject({ account: 'a', claim: ref, draft: { subject: 'Plans' } });
    expect(await store.queuedAttachments(queued.id)).toEqual(draft.attachments);
    expect(flushOutbox).toHaveBeenCalled();
  });

  it('queues a draft this device already holds only once', async () => {
    mockSession.claimDraft.mockResolvedValue('held');
    await sendScheduledNow('a', ref);
    await sendScheduledNow('a', ref);

    expect(await store.queuedMessages()).toHaveLength(1);
    expect(mockSession.claimDraft).toHaveBeenCalledTimes(1);
  });

  it('leaves an encrypted draft alone when a recipient has no key on this device', async () => {
    mockSession.openDraft.mockResolvedValue({ ...draft, encrypt: true });
    jest.mocked(encryptionPlan).mockResolvedValue({ keyring: { secret: [], public: [] }, lacking: ['you@example.com'] } as never);

    await expect(sendScheduledNow('a', ref)).rejects.toThrow('No saved key for you@example.com.');
    expect(mockSession.claimDraft).not.toHaveBeenCalled();
  });

  it('says so when another device is removing it', async () => {
    mockSession.claimDraft.mockResolvedValue('taken');

    await expect(sendScheduledNow('a', ref)).rejects.toThrow('Another of your devices is sending this message.');
    expect(await store.queuedMessages()).toEqual([]);
  });
});

describe('editScheduled', () => {
  it('keeps the draft on this device, reply and attachments included, before it leaves Drafts', async () => {
    mockSession.claimDraft.mockResolvedValue('held');
    mockSession.takeDraft.mockImplementation(async () => {
      expect(readLocalDraft('scheduled/a/Drafts/3')?.subject).toBe('Plans');
      return 'held';
    });

    const slot = await editScheduled('a', ref);

    expect(slot).toBe('scheduled/a/Drafts/3');
    expect(mockSession.takeDraft).toHaveBeenCalledWith(ref, keyword);
    expect(readLocalDraft(slot)).toMatchObject({
      account: 'a',
      to: { list: draft.to, text: '' },
      bcc: { list: draft.bcc, text: '' },
      html: '<p>Friday</p>',
      inReplyTo: 'first@example.com',
      references: ['first@example.com'],
    });
    expect(await store.draftAttachments(slot)).toMatchObject([{ filename: 'map.pdf', mimeType: 'application/pdf', size: 2 }]);
  });

  it('keeps nothing when another device took the draft over meanwhile', async () => {
    mockSession.claimDraft.mockResolvedValue('held');
    mockSession.takeDraft.mockResolvedValue('taken');

    await expect(editScheduled('a', ref)).rejects.toThrow('Another of your devices is sending this message.');
    expect(readLocalDraft('scheduled/a/Drafts/3')).toBeUndefined();
  });
});

describe('useSendLater', () => {
  it('claims what is due, leaves what is to come, and sends what it holds', async () => {
    const now = Date.now() / 1000;
    scheduledDrafts.mockResolvedValue([
      { draft: ref, sendAt: now - 60 },
      { draft: { ...ref, uid: 4 }, sendAt: now + 3600 },
    ]);
    mockSession.claimDraft.mockResolvedValue('held');

    const { unmount } = await renderHook(() => useSendLater());

    await waitFor(() => expect(flushOutbox).toHaveBeenCalled());
    expect(syncMailbox).toHaveBeenCalledWith({ account: 'a', mailbox: 'Drafts' });
    expect(mockSession.claimDraft).toHaveBeenCalledTimes(1);
    expect(mockSession.claimDraft).toHaveBeenCalledWith(ref, keyword, false);
    unmount();
  });

  it('leaves a draft its keys cannot open to another device', async () => {
    scheduledDrafts.mockResolvedValue([{ draft: ref, sendAt: Date.now() / 1000 - 60 }]);
    mockSession.openDraft.mockRejectedValue(new Error('the message is encrypted'));

    const { unmount } = await renderHook(() => useSendLater());

    await waitFor(() => expect(scheduledDrafts).toHaveBeenCalled());
    await waitFor(() => expect(mockSession.openDraft).toHaveBeenCalled());
    expect(mockSession.claimDraft).not.toHaveBeenCalled();
    expect(flushOutbox).not.toHaveBeenCalled();
    unmount();
  });
});
