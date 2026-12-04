import { useTranslation } from 'react-i18next';

import { SenderList } from '@/components/sender-list';

export default function BlockedSendersScreen() {
  const { t } = useTranslation();
  return (
    <SenderList
      pref="blockedSenders"
      title={t('settings.privacy.blockedSenders')}
      hint={t('settings.privacy.blockedSendersHint')}
      action={t('settings.privacy.unblock')}
    />
  );
}
