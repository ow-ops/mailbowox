import { useQuery } from '@tanstack/react-query';

import { core, type PgpKey } from '@/core';
import { mailStore } from '@/mail/store';
import { queryClient } from '@/utils/query-client';

// What to give out of one of your keys.
export const publicHalf = (key: PgpKey) =>
  core.pgpReadPublicKeys(new TextEncoder().encode(key.armored).buffer as ArrayBuffer)[0];

// Correspondents' keys, which check their signatures.
export const usePublicKeys = () =>
  useQuery({ queryKey: ['pgp-keys'], queryFn: async () => (await mailStore()).publicKeys() });

// Mail opened or checked with the keys of before shows differently with these.
export async function forgetSecuredBodies() {
  await (await mailStore()).forgetSecuredBodies();
  void queryClient.invalidateQueries({ queryKey: ['body'] });
}

export async function savePublicKeys(keys: PgpKey[]) {
  await (await mailStore()).savePublicKeys(keys);
  void queryClient.invalidateQueries({ queryKey: ['pgp-keys'] });
  await forgetSecuredBodies();
}

export async function deletePublicKey(fingerprint: string) {
  await (await mailStore()).deletePublicKey(fingerprint);
  void queryClient.invalidateQueries({ queryKey: ['pgp-keys'] });
  await forgetSecuredBodies();
}

// Whether another key is already kept for an address these name: a key sent in a message may be anyone's.
export async function othersKeptFor(keys: PgpKey[]) {
  const saved = await (await mailStore()).publicKeys();
  return saved.some(
    (other) =>
      !keys.some((key) => key.fingerprint === other.fingerprint) &&
      other.emails.some((email) => keys.some((key) => key.emails.includes(email))),
  );
}
