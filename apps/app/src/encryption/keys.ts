import { bytesToHex, hexToBytes, utf8ToBytes } from '@noble/hashes/utils.js';
import { getRandomBytes } from 'expo-crypto';
import * as v from 'valibot';
import { createStore, useStore } from 'zustand';

import { getAccount } from '@/accounts/store';
import type { Key } from '@/core';
import { readItem, writeItem } from '@/utils/kv';
import { shareFile } from '@/utils/share-file';
import { getSecret, setSecret } from '@/utils/secret-store';
import { open, seal } from '@/vault/crypto';

import { forgetSecuredBodies } from './public-keys';
import { ownKeysSchema, type OwnKeys } from './schema';

// The accounts' own OpenPGP keys and S/MIME certificates, by fingerprint. Some iOS releases refuse secret-store
// values over 2 KB, which an RSA key passes, so the keys are sealed in the app's storage under a key the secret
// store holds.
const KEY = 'pgp.keys';
const SEALING_KEY = 'pgp.keys.key';

const keysStore = createStore<OwnKeys>(() => ({}));

// Without its sealing key the stored copy can't be read: this device starts over, and the vault, when synced,
// brings the keys back.
async function load() {
  const saved = await getSecret(SEALING_KEY);
  const sealed = readItem(KEY);
  let sealing: Uint8Array;
  if (saved && sealed) {
    sealing = hexToBytes(saved);
    const json = new TextDecoder().decode(open(sealing, hexToBytes(sealed)));
    keysStore.setState(v.parse(ownKeysSchema, JSON.parse(json)), true);
  } else {
    sealing = getRandomBytes(32);
    await setSecret(SEALING_KEY, bytesToHex(sealing));
  }
  keysStore.subscribe((keys) => writeItem(KEY, bytesToHex(seal(sealing, utf8ToBytes(JSON.stringify(keys))))));
}

let loading: Promise<void> | null = null;

// A load that failed is tried again on the next call.
const loaded = () =>
  (loading ??= load().catch((error: unknown) => {
    loading = null;
    throw error;
  }));

async function change(entries: OwnKeys) {
  keysStore.setState(entries);
  await forgetSecuredBodies();
}

const keysOf = (keys: OwnKeys, email: string) =>
  Object.values(keys).flatMap((entry) => (entry.key && entry.account === email.toLowerCase() ? [entry.key] : []));

export async function secretKeysOf(accountId: string) {
  await loaded();
  const account = getAccount(accountId);
  return account ? keysOf(keysStore.getState(), account.email).map((key) => key.armored) : [];
}

export function useOwnKeys(email: string): Key[] {
  // A store that can't be read says so when a key is added or used.
  loaded().catch(() => undefined);
  return keysOf(useStore(keysStore), email);
}

// Every account's: mail between them can be encrypted.
export function useAllOwnKeys(): Key[] {
  loaded().catch(() => undefined);
  return Object.values(useStore(keysStore)).flatMap((entry) => (entry.key ? [entry.key] : []));
}

export async function addOwnKeys(email: string, keys: Key[]) {
  await loaded();
  const at = Date.now();
  await change(Object.fromEntries(keys.map((key) => [key.fingerprint, { account: email.toLowerCase(), updatedAt: at, key }])));
}

export async function removeOwnKey(fingerprint: string) {
  await loaded();
  const entry = keysStore.getState()[fingerprint];
  if (entry) await change({ [fingerprint]: { account: entry.account, updatedAt: Date.now(), key: null } });
}

export async function removeKeysOf(email: string) {
  await loaded();
  for (const key of keysOf(keysStore.getState(), email)) await removeOwnKey(key.fingerprint);
}

export async function getSyncedKeys() {
  await loaded();
  return keysStore.getState();
}

// Newest change wins, key by key.
export async function restoreKeys(entries: OwnKeys) {
  await loaded();
  const local = keysStore.getState();
  const newer = Object.entries(entries).filter(([fingerprint, entry]) => entry.updatedAt > (local[fingerprint]?.updatedAt ?? 0));
  if (newer.length) await change(Object.fromEntries(newer));
}

export const subscribeKeys = (listener: () => void) => keysStore.subscribe(listener);

// In groups of four, as OpenPGP programs show it to be compared aloud.
export const formatFingerprint = (fingerprint: string) => fingerprint.replace(/(.{4})(?!$)/g, '$1 ');

// S/MIME keys and certificates are PEM.
export const isOpenPgp = (key: Key) => key.armored.startsWith('-----BEGIN PGP');

export const keyKind = (key: Key) => (isOpenPgp(key) ? 'openpgp' : 'smime');

export const shareKey = (name: string, key: Key) => {
  const data = utf8ToBytes(key.armored).buffer as ArrayBuffer;
  return isOpenPgp(key) ? shareFile(`${name}.asc`, 'application/pgp-keys', data) : shareFile(`${name}.pem`, 'application/x-pem-file', data);
};
