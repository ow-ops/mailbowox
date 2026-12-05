import { useMutation } from '@tanstack/react-query';
import { router, useLocalSearchParams } from 'expo-router';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { StyleSheet, View } from 'react-native';

import { getAccount } from '@/accounts/store';
import { Button } from '@/components/button';
import { FormScreen } from '@/components/form-screen';
import { TextField } from '@/components/text-field';
import { ThemedText } from '@/components/themed-text';
import { Spacing } from '@/constants/theme';
import { core } from '@/core';
import { coreErrorKind } from '@/core/errors';
import { addOwnKeys } from '@/encryption/keys';
import { handlesError } from '@/utils/query-client';
import { pickFile } from '@/utils/pick-file';

// A key protected by a passphrase asks for it once; the key is kept without it.
export default function PgpImportScreen() {
  const { t } = useTranslation();
  const { account: id } = useLocalSearchParams<{ account: string }>();
  const email = getAccount(id)?.email ?? '';
  const [file, setFile] = useState<ArrayBuffer | null>(null);
  const [passphrase, setPassphrase] = useState('');
  const [locked, setLocked] = useState(false);

  const add = useMutation({
    meta: handlesError,
    mutationFn: ({ data, passphrase }: { data: ArrayBuffer; passphrase: string }) =>
      addOwnKeys(email, core.pgpImportSecretKeys(data, passphrase)),
    onSuccess: () => router.back(),
    onError: (error) => setLocked((was) => was || coreErrorKind(error) === 'auth'),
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
    </FormScreen>
  );
}

const styles = StyleSheet.create({
  group: {
    gap: Spacing.three,
  },
});
