import * as v from 'valibot';

import type { SyncedAccount } from '@/accounts/store';
import { ownKeysSchema, type OwnKeys } from '@/encryption/schema';
import { t } from '@/i18n';
import { prefsSchema, type Prefs } from '@/prefs/store';
import { themeStateSchema, type ThemeState } from '@/theme/store';

// Bumped when a change to the document would be misread by an older app, which then refuses it. 2: an
// account's `oauth` makes its password a refresh token.
const VERSION = 2;

// Loose objects keep fields this app doesn't know, so syncing never strips what a newer device added.
const server = v.looseObject({ host: v.string(), port: v.number(), security: v.picklist(['tls', 'startTls', 'plain']) });
const address = v.looseObject({ name: v.optional(v.string()), email: v.string() });

export const accountSchema = v.looseObject({
  email: v.string(),
  displayName: v.string(),
  imap: server,
  smtp: server,
  credentials: v.looseObject({ username: v.string(), password: v.string() }),
  oauth: v.optional(v.picklist(['microsoft', 'google'])),
  caldavUrl: v.optional(v.string()),
  carddavUrl: v.optional(v.string()),
  identities: v.optional(v.array(address)),
  signature: v.optional(v.string()),
  autocrypt: v.optional(v.picklist(['off', 'mutual'])),
});

const schema = v.looseObject({
  accounts: v.record(v.string(), v.looseObject({ updatedAt: v.number(), account: v.nullable(accountSchema) })),
  prefs: v.looseObject({ updatedAt: v.number(), value: prefsSchema }),
  // Absent from vaults written before themes synced.
  themes: v.optional(v.looseObject({ updatedAt: v.number(), value: themeStateSchema })),
  // Absent from vaults written before OpenPGP keys synced.
  keys: v.optional(ownKeysSchema),
});

// A removed account stays as an entry with no account, so the removal outlives older copies on other devices.
type AccountEntry = { updatedAt: number; account: SyncedAccount | null };

export type VaultDocument = {
  accounts: Record<string, AccountEntry>;
  prefs: { updatedAt: number; value: Prefs };
  themes?: { updatedAt: number; value: ThemeState };
  keys?: OwnKeys;
};

// Each entry keeps its own time, so the newest copy of each wins; a tie keeps the remote copy.
function mergeEntries<T extends { updatedAt: number }>(local: Record<string, T>, remote: Record<string, T>) {
  const merged = { ...remote };
  let changed = false;
  for (const [id, entry] of Object.entries(local)) {
    if (merged[id] && merged[id].updatedAt >= entry.updatedAt) continue;
    merged[id] = entry;
    changed = true;
  }
  return { merged, changed };
}

// Newest change wins, per account, per key, and for the prefs and the themes as a whole.
export function mergeDocuments(local: VaultDocument, remote: VaultDocument) {
  const accounts = mergeEntries(local.accounts, remote.accounts);
  const keys = mergeEntries(local.keys ?? {}, remote.keys ?? {});
  const localPrefs = local.prefs.updatedAt > remote.prefs.updatedAt;
  const localThemes = (local.themes?.updatedAt ?? 0) > (remote.themes?.updatedAt ?? 0);
  return {
    document: {
      ...remote,
      accounts: accounts.merged,
      prefs: localPrefs ? local.prefs : remote.prefs,
      themes: localThemes ? local.themes : remote.themes,
      keys: keys.changed ? keys.merged : remote.keys,
    },
    changed: accounts.changed || keys.changed || localPrefs || localThemes,
  };
}

export const encodeDocument = (document: VaultDocument) =>
  new TextEncoder().encode(JSON.stringify({ version: VERSION, ...document }));

function parseJson(bytes: Uint8Array): unknown {
  try {
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    return null;
  }
}

export function decodeDocument(bytes: Uint8Array): VaultDocument {
  const json = parseJson(bytes);
  if (v.is(v.looseObject({ version: v.number() }), json) && json.version > VERSION) {
    throw new Error(t('settings.devices.errors.newerVersion'));
  }
  const result = v.safeParse(schema, json);
  if (!result.success) throw new Error(t('settings.devices.errors.unreadable'));
  const { version: _version, ...document } = result.output;
  return document;
}
