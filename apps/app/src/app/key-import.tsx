import { useMutation } from '@tanstack/react-query';
import { router, useLocalSearchParams } from 'expo-router';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { StyleSheet, View } from 'react-native';

import { getAccount, setAutocrypt } from '@/accounts/store';
import { Button } from '@/components/button';
import { FormScreen } from '@/components/form-screen';
import { TextField } from '@/components/text-field';
import { ThemedText } from '@/components/themed-text';
import { Spacing } from '@/constants/theme';
import { core, type SetupMessage } from '@/core';
import { coreErrorKind } from '@/core/errors';
import { addOwnKeys, isOpenPgp, useOwnKeys } from '@/encryption/keys';
import { withSession } from '@/mail/session';
import { handlesError } from '@/utils/query-client';
import { pickFile } from '@/utils/pick-file';

// A key protected by a passphrase asks for it once; the key is kept without it. An account without an OpenPGP key can
// also take the one an Autocrypt Setup Message in its inbox carries.
export default function KeyImportScreen() {
  const { t } = useTranslation();
  const { account: id } = useLocalSearchParams<{ account: string }>();
  const email = getAccount(id)?.email ?? '';
  const [file, setFile] = useState<ArrayBuffer | null>(null);
  const [passphrase, setPassphrase] = useState('');
  const [locked, setLocked] = useState(false);
  const hasOpenPgp = useOwnKeys(email).some(isOpenPgp);
  // Undefined until looked for, null when the inbox has none.
  const [setup, setSetup] = useState<SetupMessage | null>();
  const [code, setCode] = useState('');

  const add = useMutation({
    meta: handlesError,
    mutationFn: ({ data, passphrase }: { data: ArrayBuffer; passphrase: string }) =>
      addOwnKeys(email, core.importSecretKeys(data, passphrase)),
    onSuccess: () => router.back(),
    onError: (error) => setLocked((was) => was || coreErrorKind(error) === 'auth'),
  });
  const find = useMutation({
    mutationFn: () => withSession(id, (session) => session.findSetupMessage(email)),
    onSuccess: (found) => {
      setSetup(found ?? null);
      setCode(found?.begin ?? '');
    },
  });
  const openSetup = useMutation({
    meta: handlesError,
    gcTime: 0,
    mutationFn: async ({ raw, code }: { raw: ArrayBuffer; code: string }) => {
      const { keys, prefer } = core.importSetupMessage(raw, email, code);
      await addOwnKeys(email, keys);
      setAutocrypt(id, prefer === 'mutual' ? 'mutual' : undefined);
    },
    onSuccess: () => router.back(),
  });
  const pick = useMutation({
    meta: handlesError,
    mutationFn: pickFile,
    onSuccess: (data) => {
      if (!data) return;
      setFile(data);
      // Most exported keys are protected: this finds out whether this one is.
      add.mutate({ data, passphrase: '' });
    },
  });

  return (
    <FormScreen>
      <View style={styles.group}>
        <ThemedText type="display">{t('settings.encryption.importHeadline')}</ThemedText>
        <ThemedText>{t('settings.encryption.importIntro', { email })}</ThemedText>
      </View>
      {locked ? (
        <View style={styles.group}>
          <ThemedText>{t('settings.encryption.passphraseIntro')}</ThemedText>
          <TextField
            value={passphrase}
            onChangeText={setPassphrase}
            onSubmitEditing={() => file && passphrase && add.mutate({ data: file, passphrase })}
            placeholder={t('settings.encryption.passphrase')}
            accessibilityLabel={t('settings.encryption.passphrase')}
            autoCapitalize="none"
            autoCorrect={false}
            autoComplete="current-password"
            textContentType="password"
            secureTextEntry
            returnKeyType="go"
          />
          {add.isError && add.variables.passphrase && (
            <ThemedText themeColor="danger" accessibilityLiveRegion="assertive">
              {t('settings.encryption.wrongPassphrase')}
            </ThemedText>
          )}
          <Button
            label={t('settings.encryption.importAction')}
            onPress={() => file && add.mutate({ data: file, passphrase })}
            disabled={!passphrase}
            loading={add.isPending}
          />
        </View>
      ) : (
        <View style={styles.group}>
          {(pick.isError || add.isError) && (
            <ThemedText themeColor="danger" accessibilityLiveRegion="assertive">
              {t('settings.encryption.notAKey')}
            </ThemedText>
          )}
          <Button
            label={t('settings.encryption.choose')}
            onPress={() => pick.mutate()}
            loading={pick.isPending || add.isPending}
          />
        </View>
      )}
      {!locked && !hasOpenPgp && (
        <View style={styles.group}>
          <ThemedText>{t('settings.encryption.setup.findIntro')}</ThemedText>
          {setup ? (
            <>
              <TextField
                value={code}
                onChangeText={setCode}
                onSubmitEditing={() => code && openSetup.mutate({ raw: setup.raw, code })}
                placeholder={t('settings.encryption.setup.code')}
                accessibilityLabel={t('settings.encryption.setup.code')}
                keyboardType={setup.numeric ? 'number-pad' : 'default'}
                autoCorrect={false}
                autoComplete="off"
                returnKeyType="go"
              />
              {openSetup.isError && (
                <ThemedText themeColor="danger" accessibilityLiveRegion="assertive">
                  {coreErrorKind(openSetup.error) === 'auth'
                    ? t('settings.encryption.setup.wrongCode')
                    : t('settings.encryption.setup.unreadable')}
                </ThemedText>
              )}
              <Button
                label={t('settings.encryption.importAction')}
                onPress={() => openSetup.mutate({ raw: setup.raw, code })}
                disabled={!code}
                loading={openSetup.isPending}
              />
            </>
          ) : (
            <>
              {setup === null && <ThemedText themeColor="muted">{t('settings.encryption.setup.notFound', { email })}</ThemedText>}
              <Button label={t('settings.encryption.setup.find')} variant="outline" onPress={() => find.mutate()} loading={find.isPending} />
            </>
          )}
        </View>
      )}
    </FormScreen>
  );
}

const styles = StyleSheet.create({
  group: {
    gap: Spacing.three,
  },
});
