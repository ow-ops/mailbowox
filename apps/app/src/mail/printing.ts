import type { TFunction } from 'i18next';

import { secretKeysOf } from '@/encryption/keys';

import { printHtml } from './print';
import { printDocument } from './print-document';
import type { StoredItem } from './refs';
import { withSession } from './session';
import { mailStore } from './store';

export async function printConversation(t: TFunction, messages: StoredItem[]) {
  const store = await mailStore();
  const bodies = await Promise.all(
    messages.map(async (item) => {
      const cached = await store.cachedBody(item, false);
      if (cached) return { item, body: cached };
      const secretKeys = await secretKeysOf(item.account);
      return { item, body: await withSession(item.account, (s) => store.fetchBody(s, item, false, secretKeys)) };
    }),
  );
  await printHtml(printDocument(t, bodies));
}
