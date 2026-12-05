import { useMutation } from '@tanstack/react-query';
import { router, useLocalSearchParams } from 'expo-router';
import { useTranslation } from 'react-i18next';

import { useAccounts, type Account } from '@/accounts/store';
import { Row, Section, SettingsScreen } from '@/components/settings';
import { core, type PgpKey } from '@/core';
import { addOwnKeys, formatFingerprint, removeOwnKey, shareKey, useOwnKeys } from '@/encryption/keys';
import { usePublicKeys } from '@/encryption/public-keys';
import { confirmAction } from '@/utils/dialog';

export default function EncryptionScreen() {
  const { account: id } = useLocalSearchParams<{ account: string }>();
  const account = useAccounts().find((a) => a.id === id);
  return account ? <Encryption account={account} /> : null;
}

function Encryption({ account }: { account: Account }) {
  const { t } = useTranslation();
  const keys = useOwnKeys(account.email);
  const others = usePublicKeys().data ?? [];
  const create = useMutation({
    mutationFn: () => addOwnKeys(account.email, [core.pgpGenerateKey(account.displayName, account.email)]),
  });

  const sharePublic = (key: PgpKey) => {
    const [half] = core.pgpReadPublicKeys(new TextEncoder().encode(key.armored).buffer as ArrayBuffer);
    void shareKey(account.email, half.armored);
  };
  const exportSecret = (key: PgpKey) =>
    confirmAction(t('settings.encryption.exportWarning'), t('settings.encryption.exportSecret'), () => {
      void shareKey(`${account.email}-secret`, key.armored);
    });
  const remove = (key: PgpKey) =>
    confirmAction(t('settings.encryption.removeWarning'), t('settings.encryption.remove'), () => {
      void removeOwnKey(key.fingerprint);
    });
  return (
    <SettingsScreen title={t('settings.encryption.title')}>
      {keys.map((key) => (
        <Section key={key.fingerprint} title={key.userIds[0] ?? account.email} footer={formatFingerprint(key.fingerprint)}>
          <Row title={t('settings.encryption.sharePublic')} onPress={() => sharePublic(key)} />
          <Row title={t('settings.encryption.exportSecret')} onPress={() => exportSecret(key)} />
          <Row title={t('settings.encryption.remove')} destructive onPress={() => remove(key)} />
        </Section>
      ))}
      <Section title={keys.length ? undefined : t('settings.encryption.own')} footer={t('settings.encryption.ownHint')}>
        <Row title={t('settings.encryption.create')} loading={create.isPending} onPress={() => create.mutate()} />
        <Row
          title={t('settings.encryption.import')}
          chevron
          onPress={() => router.push({ pathname: '/pgp-import', params: { account: account.id } })}
        />
      </Section>
      <Section footer={t('settings.encryption.othersHint')}>
        <Row
          title={t('settings.encryption.others')}
          value={String(others.length)}
          chevron
          onPress={() => router.push('/public-keys')}
        />
      </Section>
    </SettingsScreen>
  );
}
