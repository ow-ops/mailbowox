import type { Key } from '@/core';

const mockStorage = new Map<string, string>();
const mockSecrets = new Map<string, string>();

jest.mock('@/accounts/store', () => ({
  getAccount: (id: string) => (id === 'a' ? { email: 'Ada@Example.org' } : undefined),
}));
jest.mock('@/utils/kv', () => ({
  readItem: (key: string) => mockStorage.get(key) ?? null,
  writeItem: (key: string, value: string) => mockStorage.set(key, value),
}));
jest.mock('@/utils/secret-store', () => ({
  getSecret: async (key: string) => mockSecrets.get(key) ?? null,
  setSecret: async (key: string, value: string) => void mockSecrets.set(key, value),
}));
const mockForget = jest.fn(async () => undefined);
jest.mock('@/encryption/public-keys', () => ({ forgetSecuredBodies: () => mockForget() }));
jest.mock('@/utils/share-file', () => ({}));
// Sealing only XORs with the key's first byte here: enough to tell sealed from plain.
jest.mock('@/vault/crypto', () => ({
  seal: (key: Uint8Array, data: Uint8Array) => data.map((byte) => byte ^ (key[0] | 1)),
  open: (key: Uint8Array, data: Uint8Array) => data.map((byte) => byte ^ (key[0] | 1)),
}));

const key = (fingerprint: string): Key => ({
  armored: `secret ${fingerprint}`,
  fingerprint,
  emails: ['ada@example.org'],
  userIds: [],
  createdAt: 0,
  postQuantum: false,
});

// A fresh module, as after a restart, reading what the last one stored.
const restart = () => {
  jest.resetModules();
  return jest.requireActual<typeof import('@/encryption/keys')>('@/encryption/keys');
};

beforeEach(() => {
  mockStorage.clear();
  mockSecrets.clear();
  mockForget.mockClear();
});

describe('own OpenPGP keys', () => {
  it('keeps keys sealed, by account, across a restart', async () => {
    const keys = restart();
    await keys.addOwnKeys('ada@example.org', [key('A')]);
    await keys.addOwnKeys('bob@example.org', [key('B')]);
    expect(mockStorage.get('pgp.keys')).not.toContain('secret');
    expect(await restart().secretKeysOf('a')).toEqual(['secret A']);
  });

  it('leaves a removal behind, so the vault carries it to other devices', async () => {
    const keys = restart();
    await keys.addOwnKeys('ada@example.org', [key('A'), key('B')]);
    await keys.removeOwnKey('A');
    expect(await keys.secretKeysOf('a')).toEqual(['secret B']);
    expect((await keys.getSyncedKeys()).A).toMatchObject({ key: null });
    await keys.removeKeysOf('Ada@Example.org');
    expect(await keys.secretKeysOf('a')).toEqual([]);
  });

  it('restores only what is newer than its own copy', async () => {
    const keys = restart();
    await keys.addOwnKeys('ada@example.org', [key('A')]);
    await keys.removeOwnKey('A');
    const removedAt = (await keys.getSyncedKeys()).A.updatedAt;
    mockForget.mockClear();
    await keys.restoreKeys({
      A: { account: 'ada@example.org', updatedAt: removedAt - 1, key: key('A') },
      B: { account: 'ada@example.org', updatedAt: 1, key: key('B') },
    });
    expect(await keys.secretKeysOf('a')).toEqual(['secret B']);
    // Mail opened with the keys of before shows anew.
    expect(mockForget).toHaveBeenCalledTimes(1);
  });

  it('starts over when the secret store lost the sealing key', async () => {
    await restart().addOwnKeys('ada@example.org', [key('A')]);
    mockSecrets.clear();
    expect(await restart().secretKeysOf('a')).toEqual([]);
  });
});
