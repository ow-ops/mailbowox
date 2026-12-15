import { useMutation } from '@tanstack/react-query';
import { router, useLocalSearchParams } from 'expo-router';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { StyleSheet } from 'react-native';

import { accountConfig, setAutocrypt, useAccounts, type Account } from '@/accounts/store';
import { Row, Section, SettingsScreen, ToggleRow } from '@/components/settings';
import { ThemedText } from '@/components/themed-text';
import { Fonts, Spacing } from '@/constants/theme';
import { core, type Key } from '@/core';
import {
  addOwnKeys,
  formatFingerprint,
  isOpenPgp,
  keyKind,
  removeOwnKey,
  secretKeysOf,
  shareKey,
  useOwnKeys,
} from '@/encryption/keys';
import { publicHalf, usePublicKeys } from '@/encryption/public-keys';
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
  const addPostQuantum = useMutation({
    mutationFn: (key: Key) => addOwnKeys(account.email, [core.pgpAddPostQuantumSubkey(key.armored)]),
  });
  // The Setup Code lives on this screen only: never stored, and gone once dismissed.
  const [setupCode, setSetupCode] = useState<string>();
  const sendSetup = useMutation({
    gcTime: 0,
    mutationFn: async () =>
      core.sendSetupMessage(
        await accountConfig(account),
        { secret: await secretKeysOf(account.id), public: [] },
        account.autocrypt === 'mutual' ? 'mutual' : 'noPreference',
      ),
    onSuccess: setSetupCode,
  });

  const sharePublic = (key: Key) => {
    void shareKey(account.email, publicHalf(key));
  };
  const exportSecret = (key: Key) =>
    confirmAction(t('settings.encryption.exportWarning'), t('settings.encryption.exportSecret'), () => {
      void shareKey(`${account.email}-secret`, key);
    });
  const remove = (key: Key) =>
    confirmAction(t('settings.encryption.removeWarning'), t('settings.encryption.remove'), () => {
      void removeOwnKey(key.fingerprint);
    });
  return (
    <SettingsScreen title={t('settings.encryption.title')}>
      {keys.map((key) => (
        <Section
          key={key.fingerprint}
          title={key.userIds[0] ?? account.email}
          footer={`${t(`settings.encryption.kind.${keyKind(key)}`)} · ${formatFingerprint(key.fingerprint)}`}>
          <Row title={t(`settings.encryption.sharePublic.${keyKind(key)}`)} onPress={() => sharePublic(key)} />
          {isOpenPgp(key) && !key.postQuantum && (
            <Row
              title={t('settings.encryption.addPostQuantum')}
              loading={addPostQuantum.isPending && addPostQuantum.variables === key}
              onPress={() =>
                confirmAction(t('settings.encryption.addPostQuantumWarning'), t('settings.encryption.addPostQuantum'), () =>
                  addPostQuantum.mutate(key),
                )
              }
            />
          )}
          <Row title={t('settings.encryption.exportSecret')} onPress={() => exportSecret(key)} />
          <Row title={t('settings.encryption.remove')} destructive onPress={() => remove(key)} />
        </Section>
      ))}
      <Section title={keys.length ? undefined : t('settings.encryption.own')} footer={t('settings.encryption.ownHint')}>
        <Row title={t('settings.encryption.create')} loading={create.isPending} onPress={() => create.mutate()} />
        <Row
          title={t('settings.encryption.import')}
          chevron
          onPress={() => router.push({ pathname: '/key-import', params: { account: account.id } })}
        />
      </Section>
      {keys.some(isOpenPgp) && (
        <Section title={t('settings.encryption.autocrypt.title')} footer={t('settings.encryption.autocrypt.hint')}>
          <ToggleRow
            title={t('settings.encryption.autocrypt.announce')}
            value={account.autocrypt !== 'off'}
            onValueChange={(on) => setAutocrypt(account.id, on ? undefined : 'off')}
          />
          <ToggleRow
            title={t('settings.encryption.autocrypt.mutual')}
            value={account.autocrypt === 'mutual'}
            disabled={account.autocrypt === 'off'}
            onValueChange={(on) => setAutocrypt(account.id, on ? 'mutual' : undefined)}
          />
          <Row
            title={t('settings.encryption.setup.send')}
            loading={sendSetup.isPending}
            onPress={() =>
              confirmAction(t('settings.encryption.setup.sendWarning'), t('settings.encryption.setup.sendAction'), () =>
                sendSetup.mutate(),
              )
            }
          />
        </Section>
      )}
      {setupCode && (
        <Section title={t('settings.encryption.setup.codeTitle')} footer={t('settings.encryption.setup.codeHint')}>
          <ThemedText selectable accessibilityLiveRegion="polite" style={styles.code}>
            {[0, 3, 6].map((at) => setupCode.split('-').slice(at, at + 3).join('-')).join('-\n')}
          </ThemedText>
          <Row title={t('settings.encryption.setup.done')} onPress={() => setSetupCode(undefined)} />
        </Section>
      )}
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

const styles = StyleSheet.create({
  code: {
    fontFamily: Fonts.mono,
    fontSize: 22,
    lineHeight: 32,
    paddingHorizontal: Spacing.three,
    paddingBottom: Spacing.three,
  },
});
