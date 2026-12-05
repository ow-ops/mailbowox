import { addDays, getUnixTime, isMonday, nextMonday, set } from 'date-fns';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';

import { Button } from '@/components/button';
import { SendTimePicker } from '@/components/send-time-picker';
import { Row, Section, SettingsScreen } from '@/components/settings';
import { ThemedText } from '@/components/themed-text';
import { pickSendTime } from '@/mail/send-later';
import { laterTime } from '@/utils/time';

const at = (day: Date, hours: number) => set(day, { hours, minutes: 0, seconds: 0, milliseconds: 0 });

// This evening while the afternoon lasts, tomorrow morning, and Monday morning unless that is tomorrow.
function presets(now: Date) {
  const tomorrow = addDays(now, 1);
  return [
    ...(now.getHours() < 17 ? [{ key: 'laterToday', at: at(now, 18) } as const] : []),
    { key: 'tomorrow', at: at(tomorrow, 8) } as const,
    ...(isMonday(tomorrow) ? [] : [{ key: 'monday', at: at(nextMonday(now), 8) } as const]),
  ];
}

export default function SendLaterScreen() {
  const { t } = useTranslation();
  const [now] = useState(() => new Date());
  const [custom, setCustom] = useState(() => at(addDays(now, 1), 9));
  const future = custom > new Date();
  return (
    <SettingsScreen title={t('compose.later.title')}>
      <Section footer={t('compose.later.note')}>
        {presets(now).map(({ key, at }) => (
          <Row
            key={key}
            title={t(`compose.later.${key}`)}
            value={laterTime(getUnixTime(at), now)}
            onPress={() => pickSendTime(getUnixTime(at))}
          />
        ))}
      </Section>
      <Section title={t('compose.later.pick')}>
        <SendTimePicker value={custom} minimum={now} onChange={setCustom} />
        {!future && (
          <ThemedText type="meta" themeColor="danger">
            {t('compose.later.past')}
          </ThemedText>
        )}
        <Button label={t('compose.later.schedule')} disabled={!future} onPress={() => pickSendTime(getUnixTime(custom))} />
      </Section>
    </SettingsScreen>
  );
}
