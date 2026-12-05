import type { Draft, DraftAttachment, DraftRef, OutgoingAttachment, Key, QueuedMessage } from '@/core';

// The outbox and draft attachments of the core's store, in memory, for tests of the code around them.
let next = 1;
const queue = new Map<number, QueuedMessage & { attachments: OutgoingAttachment[] }>();
const drafts = new Map<string, DraftAttachment[]>();
const keys: Key[] = [];

export const store = {
  enqueue: async (account: string, { attachments, ...draft }: Draft, error: string | null, claim?: DraftRef) => {
    const id = next++;
    queue.set(id, { id, account, queuedAt: 0, error, draft: { ...draft, attachments: [] }, attachments, claim });
    return id;
  },
  queuedMessages: async () => [...queue.values()].map(({ attachments: _, ...queued }) => queued),
  queuedMessage: async (id: number) => {
    const found = queue.get(id);
    if (!found) return undefined;
    const { attachments: _, ...queued } = found;
    return queued;
  },
  queuedAttachments: async (id: number) => queue.get(id)?.attachments ?? [],
  removeQueued: async (id: number) => void queue.delete(id),
  setQueuedError: async (id: number, error: string | null) => {
    const found = queue.get(id);
    if (found) found.error = error;
  },
  dropQueuedClaim: async (id: number) => {
    const found = queue.get(id);
    if (found) found.claim = undefined;
  },
  setDraftAttachments: jest.fn(async (slot: string, list: DraftAttachment[]) => void drafts.set(slot, list)),
  draftAttachments: async (slot: string) => drafts.get(slot) ?? [],
  publicKeys: async () => keys,
  savePublicKeys: async (saved: Key[]) => void keys.push(...saved),
  // The core's plan without Autocrypt: your own public halves, then each address's saved keys.
  encryptionPlan: async (secret: string[], own: string[], addresses: string[]) => {
    const wanted = addresses.map((address) => address.toLowerCase());
    const saved = keys.filter((key) => key.emails.some((email) => wanted.includes(email)));
    return { keyring: { secret, public: [...own, ...saved.map((key) => key.armored)] }, lacking: [], recommendation: 'available' };
  },
  clear: () => {
    queue.clear();
    drafts.clear();
    keys.length = 0;
  },
};

export const mailStore = async () => store;
