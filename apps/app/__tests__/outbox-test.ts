import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react-native';
import { createElement, type ReactNode } from 'react';

import type { Draft } from '@/core';
import i18n, { t } from '@/i18n';
import { store } from '../jest/mail-store';
import { explainSendError, restoreError } from '@/core/errors';
import { cancelQueued, flushOutbox, holdMessage, releaseMessage, sendAgain, useFlushOutbox } from '@/mail/outbox';
import { withSession } from '@/mail/session';
import { isOnline } from '@/utils/network';

jest.mock('@/mail/store', () => jest.requireActual('../jest/mail-store'));
jest.mock('@/utils/network', () => ({ isOnline: jest.fn(() => true), useOnline: () => true }));
jest.mock('@/utils/query-client', () => ({ invalidateMail: jest.fn() }));
jest.mock('@/hooks/use-app-active', () => ({ useAppActive: () => true }));
jest.mock('@/mail/session', () => ({ withSession: jest.fn() }));
jest.mock('@/utils/kv', () => {
  const items = new Map<string, string>();
  return { readItem: (key: string) => items.get(key) ?? null, writeItem: (key: string, value: string) => void items.set(key, value) };
});
jest.mock('@/mail/sync', () => ({ syncMailbox: jest.fn(), useSyncErrors: () => ({}) }));
jest.mock('@/accounts/store', () => ({
  accountConfig: async () => ({}),
  getAccount: (id: string) => ({ id }),
}));
jest.mock('@/core', () => ({ core: { sendMessage: jest.fn(), readPublicKeys: jest.fn() } }));
jest.mock('@/encryption/keys', () => ({ secretKeysOf: async () => ['own secret'], getSyncedKeys: jest.fn(async () => ({})) }));

const { core } = jest.requireMock<{ core: { sendMessage: jest.Mock; readPublicKeys: jest.Mock } }>('@/core');
const { getSyncedKeys } = jest.requireMock<{ getSyncedKeys: jest.Mock }>('@/encryption/keys');
const online = isOnline as jest.Mock;

const draft = (subject: string): Draft => ({
  from: { email: 'me@example.com' },
  to: [{ email: 'you@example.com' }],
  cc: [],
  bcc: [],
  subject,
  text: 'hello',
  references: [],
  encrypt: false,
  attachments: [{ filename: 'note.bin', mimeType: 'application/octet-stream', data: new Uint8Array([1, 2, 3]).buffer }],
});

const explained = (stored: string | null) => stored && explainSendError(restoreError(stored));

const summaryOf = (stored: string | null) => (stored ? explainSendError(restoreError(stored)).summary : null);

const subjects = async () => (await store.queuedMessages()).map((message) => message.draft.subject);

const failure = (tag: string) => Object.assign(new Error(tag), { tag });

beforeEach(async () => {
  online.mockReturnValue(true);
  core.sendMessage.mockReset();
  for (const { id } of await store.queuedMessages()) await cancelQueued(id);
  store.clear();
});

describe('flushOutbox', () => {
  it('sends queued messages oldest first, attachments included, and empties the queue', async () => {
    await store.enqueue('a', draft('first'), null);
    await store.enqueue('a', draft('second'), null);
    core.sendMessage.mockResolvedValue(new Uint8Array());

    await flushOutbox();

    const sent = core.sendMessage.mock.calls.map(([, sentDraft]: [unknown, Draft]) => sentDraft);
    expect(sent.map((d) => d.subject)).toEqual(['first', 'second']);
    expect(new Uint8Array(sent[0].attachments[0].data)).toEqual(new Uint8Array([1, 2, 3]));
    expect(await subjects()).toEqual([]);
  });

  it('hands over the keys an encrypted message needs, read when it goes out', async () => {
    await store.enqueue('a', { ...draft('secret'), encrypt: true, bcc: [{ email: 'Hidden@example.com' }] }, null);
    await store.enqueue('a', draft('plain'), null);
    const key = (email: string) => ({ armored: email, fingerprint: email, emails: [email], userIds: [], createdAt: 0, postQuantum: false });
    await store.savePublicKeys([key('you@example.com'), key('hidden@example.com'), key('other@example.com')]);
    core.sendMessage.mockResolvedValue(new Uint8Array());

    await flushOutbox();

    expect(core.sendMessage.mock.calls.map(([, , keyring]) => keyring)).toEqual([
      { secret: ['own secret'], public: ['you@example.com', 'hidden@example.com'] },
      // For its Autocrypt header.
      { secret: ['own secret'], public: [] },
    ]);
  });

  it("encrypts to your other accounts with their keys' public halves", async () => {
    await store.enqueue('a', { ...draft('to myself'), encrypt: true, to: [{ email: 'other@example.com' }] }, null);
    getSyncedKeys.mockResolvedValueOnce({ F: { account: 'other@example.com', updatedAt: 1, key: { armored: 'secret' } } });
    core.readPublicKeys.mockReturnValue([{ armored: 'public half', emails: ['other@example.com'] }]);
    core.sendMessage.mockResolvedValue(new Uint8Array());

    await flushOutbox();

    expect(core.sendMessage.mock.lastCall[2]).toEqual({ secret: ['own secret'], public: ['public half'] });
  });

  it('keeps everything queued when the connection drops mid-run', async () => {
    await store.enqueue('a', draft('first'), null);
    await store.enqueue('a', draft('second'), null);
    core.sendMessage.mockRejectedValue(failure('Network'));

    await flushOutbox();

    expect(core.sendMessage).toHaveBeenCalledTimes(1);
    expect(await subjects()).toEqual(['first', 'second']);
  });

  it('records why a message was refused and still sends the next one', async () => {
    await store.enqueue('a', draft('refused'), null);
    await store.enqueue('a', draft('fine'), null);
    core.sendMessage.mockRejectedValueOnce(failure('Invalid')).mockResolvedValue(new Uint8Array());

    await flushOutbox();

    const left = await store.queuedMessages();
    expect(left.map((message) => [message.draft.subject, explained(message.error)])).toEqual([
      ['refused', { summary: "Part of the message isn't valid.", detail: 'Invalid' }],
    ]);
  });
});

describe('flushOutbox when sending may have succeeded', () => {
  const queueOne = async (subject: string) => {
    await store.enqueue('a', draft(subject), null);
  };

  it('holds a message the server never confirmed, and sends it again only when asked', async () => {
    await queueOne('maybe sent');
    core.sendMessage.mockRejectedValueOnce(failure('Unconfirmed')).mockResolvedValue(new Uint8Array());

    await flushOutbox();
    await flushOutbox();

    expect(core.sendMessage).toHaveBeenCalledTimes(1);
    const [left] = await store.queuedMessages();
    expect(summaryOf(left.error)).toMatch(/Send it again only if the recipients didn't get it/);

    await sendAgain(left.id);

    expect(core.sendMessage).toHaveBeenCalledTimes(2);
    expect(await subjects()).toEqual([]);
  });

  it('marks a message as possibly sent while it goes out, so an app stopped mid-send holds it', async () => {
    await queueOne('interrupted');
    let during: string | null = null;
    core.sendMessage.mockImplementation(async () => {
      [{ error: during }] = await store.queuedMessages();
      return new Uint8Array();
    });

    await flushOutbox();

    expect(summaryOf(during)).toMatch(/connection dropped before the server confirmed it/);
    expect(await subjects()).toEqual([]);
  });

  it('keeps the earlier failure of a message the connection dropped before sending', async () => {
    await queueOne('refused before');
    core.sendMessage.mockRejectedValueOnce(failure('Protocol')).mockRejectedValue(failure('Network'));

    await flushOutbox();
    await flushOutbox();

    const [left] = await store.queuedMessages();
    expect(summaryOf(left.error)).toBe("The server didn't accept it.");
  });
});

describe('flushOutbox errors', () => {
  it('records a certificate failure instead of waiting silently', async () => {
    await store.enqueue('a', draft('bad certificate'), null);
    core.sendMessage.mockRejectedValue(failure('Tls'));

    await flushOutbox();

    const [left] = await store.queuedMessages();
    expect(explained(left.error)).toEqual({ summary: "Couldn't set up a secure connection to the server.", detail: 'Tls' });
  });
});

describe('outbox errors in French', () => {
  beforeAll(() => i18n.changeLanguage('fr'));
  afterAll(() => i18n.changeLanguage('en'));

  it('explains a refused message in the language it is shown in, keeping the server reply', async () => {
    await store.enqueue('a', draft('refusé'), null);
    core.sendMessage.mockRejectedValue(failure('Protocol'));

    await flushOutbox();

    const [left] = await store.queuedMessages();
    expect(explained(left.error)).toEqual({ summary: 'Le serveur ne l’a pas accepté.', detail: 'Protocol' });
  });
});

describe('useFlushOutbox', () => {
  beforeEach(() => jest.useFakeTimers({ doNotFake: ['nextTick', 'setImmediate', 'queueMicrotask'] }));
  afterEach(() => jest.useRealTimers());

  const wrapper = ({ children }: { children: ReactNode }) =>
    createElement(QueryClientProvider, { client: new QueryClient() }, children);

  it('retries a message the server could not take after 30 seconds, then backs off', async () => {
    await store.enqueue('a', draft('later'), null);
    core.sendMessage.mockRejectedValue(failure('Network'));

    const { unmount } = await renderHook(useFlushOutbox, { wrapper });
    await waitFor(() => expect(core.sendMessage).toHaveBeenCalledTimes(1));
    await act(() => jest.advanceTimersByTimeAsync(30_000));
    expect(core.sendMessage).toHaveBeenCalledTimes(2);
    await act(() => jest.advanceTimersByTimeAsync(30_000));
    expect(core.sendMessage).toHaveBeenCalledTimes(2);
    await act(() => jest.advanceTimersByTimeAsync(30_000));
    expect(core.sendMessage).toHaveBeenCalledTimes(3);
    await unmount();
  });
});

describe('flushOutbox while the user cancels', () => {
  it('does not send a message cancelled while an earlier one was sending', async () => {
    await store.enqueue('a', draft('first'), null);
    await store.enqueue('a', draft('cancelled'), null);
    const [, cancelled] = await store.queuedMessages();
    let accept = () => {};
    core.sendMessage.mockImplementationOnce(() => new Promise((resolve) => (accept = () => resolve(new Uint8Array()))));

    const flushing = flushOutbox();
    await waitFor(() => expect(core.sendMessage).toHaveBeenCalledTimes(1));
    await cancelQueued(cancelled.id);
    accept();
    await flushing;

    expect(core.sendMessage).toHaveBeenCalledTimes(1);
    expect(await subjects()).toEqual([]);
  });

  it('shares one run between concurrent flushes', async () => {
    await store.enqueue('a', draft('once'), null);
    core.sendMessage.mockResolvedValue(new Uint8Array());

    await Promise.all([flushOutbox(), flushOutbox()]);

    expect(core.sendMessage).toHaveBeenCalledTimes(1);
  });
});

describe('holdMessage', () => {
  it('keeps a message out of the runs until it is released', async () => {
    core.sendMessage.mockResolvedValue(new Uint8Array());
    const id = await holdMessage('a', draft('held'));

    await flushOutbox();
    expect(core.sendMessage).not.toHaveBeenCalled();

    await releaseMessage(id);
    expect(core.sendMessage).toHaveBeenCalledTimes(1);
    expect(await subjects()).toEqual([]);
  });

  it('sends the messages queued around a held one', async () => {
    core.sendMessage.mockResolvedValue(new Uint8Array());
    await holdMessage('a', draft('held'));
    await store.enqueue('a', draft('free'), null);

    await flushOutbox();

    expect(await subjects()).toEqual(['held']);
  });
});

describe('cancelQueued', () => {
  it('removes the message so it is never sent', async () => {
    await store.enqueue('a', draft('cancelled'), null);
    const [{ id }] = await store.queuedMessages();

    await cancelQueued(id);
    await flushOutbox();

    expect(core.sendMessage).not.toHaveBeenCalled();
  });
});

describe('a message to send later', () => {
  const claim = { mailbox: 'Drafts', uidValidity: 7, uid: 3 };
  const takeDraft = jest.fn();
  beforeEach(() => {
    takeDraft.mockReset();
    jest.mocked(withSession).mockImplementation(async (_account, run) => run({ takeDraft } as never));
    core.sendMessage.mockResolvedValue(new Uint8Array());
  });

  it('goes out once its draft is removed under the claim of this device, which it then drops', async () => {
    takeDraft.mockResolvedValue('held');
    await store.enqueue('a', draft('later'), null, claim);

    await flushOutbox();

    expect(takeDraft).toHaveBeenCalledWith(claim, expect.stringMatching(/^\$mbxsend-[0-9a-f]{16}$/));
    expect(core.sendMessage).toHaveBeenCalledTimes(1);
    expect(await subjects()).toEqual([]);
  });

  it('is left to the device that took the draft over', async () => {
    takeDraft.mockResolvedValue('taken');
    await store.enqueue('a', draft('later'), null, claim);

    await flushOutbox();

    expect(core.sendMessage).not.toHaveBeenCalled();
    expect(await subjects()).toEqual([]);
  });

  it('takes its draft out of Drafts when cancelled, so no device sends it', async () => {
    takeDraft.mockResolvedValue('held');
    const id = await store.enqueue('a', draft('later'), null, claim);

    await cancelQueued(id);

    expect(takeDraft).toHaveBeenCalledWith(claim, expect.any(String));
    expect(await subjects()).toEqual([]);
  });

  it('waits for the user when its draft left Drafts some other way, and then goes out', async () => {
    takeDraft.mockResolvedValue('gone');
    const id = await store.enqueue('a', draft('later'), null, claim);

    await flushOutbox();
    expect(core.sendMessage).not.toHaveBeenCalled();
    expect(summaryOf((await store.queuedMessage(id))!.error)).toBe(t('mail.outbox.errors.leftDrafts'));

    await sendAgain(id);
    expect(core.sendMessage).toHaveBeenCalledTimes(1);
    expect(takeDraft).toHaveBeenCalledTimes(1);
  });
});
