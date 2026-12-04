import { useMutation } from '@tanstack/react-query';
import { router, useLocalSearchParams } from 'expo-router';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';

import { Button } from '@/components/button';
import { FormScreen } from '@/components/form-screen';
import { TextField } from '@/components/text-field';
import { ThemedText } from '@/components/themed-text';
import type { Mailbox } from '@/core';
import { explainError } from '@/core/errors';
import { mailboxLabel } from '@/mail/mailboxes';
import { useMailboxes } from '@/mail/queries';
import { renameFolder } from '@/mail/sync';
import { showError } from '@/utils/toast';

export default function FolderNameScreen() {
  const { account, folder: name } = useLocalSearchParams<{ account: string; folder: string }>();
  const folder = useMailboxes(account).data?.mailboxes.find((m) => m.name === name);
  return folder ? <NameForm account={account} folder={folder} /> : null;
}

function NameForm({ account, folder }: { account: string; folder: Mailbox }) {
  const { t } = useTranslation();
  const [name, setName] = useState(mailboxLabel(folder));
  const leaf = name.trim();
  const nested = !!folder.delimiter && leaf.includes(folder.delimiter);
  const changed = !!leaf && !nested && leaf !== mailboxLabel(folder);
  const rename = useMutation({
    mutationFn: () => renameFolder(account, folder, leaf),
    onSuccess: () => router.back(),
    onError: (error) => showError(t('common.actionFailed'), explainError(error).summary),
  });
  const save = () => {
    if (changed) rename.mutate();
  };

  return (
    <FormScreen>
      <TextField
        value={name}
        onChangeText={setName}
        accessibilityLabel={t('mail.folders.name')}
        autoFocus
        returnKeyType="done"
        onSubmitEditing={save}
      />
      {nested && <ThemedText type="meta">{t('mail.folders.delimiter', { delimiter: folder.delimiter })}</ThemedText>}
      <Button
        label={t('mail.folders.rename')}
        disabled={!changed}
        loading={rename.isPending}
        onPress={save}
      />
    </FormScreen>
  );
}
