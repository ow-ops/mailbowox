import { useTranslation } from 'react-i18next';

import { SenderList } from '@/components/sender-list';

export default function RemoteSendersScreen() {
  const { t } = useTranslation();
  return (
    <SenderList
      pref="remoteSenders"
      title={t('settings.privacy.remoteSenders')}
      hint={t('settings.privacy.remoteSendersHint')}
      action={t('settings.privacy.stopLoading')}
    />
  );
}
