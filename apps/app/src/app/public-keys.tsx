import { useMutation } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';

import { Row, Section, SettingsScreen } from '@/components/settings';
import { core, type Key } from '@/core';
import { formatFingerprint, keyKind, shareKey } from '@/encryption/keys';
import { deletePublicKey, savePublicKeys, usePublicKeys } from '@/encryption/public-keys';
import { ask, confirmAction } from '@/utils/dialog';
import { pickFile } from '@/utils/pick-file';
import { handlesError } from '@/utils/query-client';
import { showError, showToast } from '@/utils/toast';

export default function PublicKeysScreen() {
  const { t } = useTranslation();
  const keys = usePublicKeys().data ?? [];
  const add = useMutation({
    meta: handlesError,
    mutationFn: async () => {
      const data = await pickFile();
      if (!data) return [];
      const keys = core.readPublicKeys(data);
      await savePublicKeys(keys);
      return keys;
    },
    onSuccess: (added) => added.length && showToast(t('settings.encryption.added', { count: added.length })),
    onError: () => showError(t('settings.encryption.notAKey')),
  });

  const manage = (key: Key) =>
    ask(formatFingerprint(key.fingerprint), [
      {
        label: t(`settings.encryption.share.${keyKind(key)}`),
        onPress: () => void shareKey(key.emails[0] ?? key.fingerprint, key),
      },
      {
        label: t('settings.encryption.remove'),
        style: 'destructive',
        onPress: () =>
          confirmAction(t('settings.encryption.removeOther', { name: key.userIds[0] ?? key.fingerprint }), t('settings.encryption.remove'), () => {
            void deletePublicKey(key.fingerprint);
          }),
      },
      { label: t('common.cancel'), style: 'cancel' },
    ]);

  return (
    <SettingsScreen title={t('settings.encryption.others')}>
      <Section footer={t('settings.encryption.othersHint')}>
        {keys.map((key) => (
          <Row
            key={key.fingerprint}
            title={key.userIds[0] ?? key.fingerprint}
            detail={`${t(`settings.encryption.kind.${keyKind(key)}`)} · ${formatFingerprint(key.fingerprint)}`}
            onPress={() => manage(key)}
          />
        ))}
        <Row title={t('settings.encryption.importOther')} loading={add.isPending} onPress={() => add.mutate()} />
      </Section>
    </SettingsScreen>
  );
}
