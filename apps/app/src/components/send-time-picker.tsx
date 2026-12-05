import { DateTimePicker } from '@expo/ui/community/datetime-picker';
import { format } from 'date-fns';
import { useState } from 'react';
import { useTranslation } from 'react-i18next';

import { Row } from '@/components/settings';
import { useTheme } from '@/hooks/use-theme';
import { dateLocale } from '@/i18n';

export type SendTimePickerProps = { value: Date; minimum: Date; onChange: (date: Date) => void };

// Android picks the day and the time in two dialogs.
export function SendTimePicker({ value, minimum, onChange }: SendTimePickerProps) {
  const { t } = useTranslation();
  const theme = useTheme();
  const [open, setOpen] = useState<'date' | 'time'>();
  const locale = dateLocale();
  return (
    <>
      <Row title={t('compose.later.date')} value={format(value, 'PPP', { locale })} onPress={() => setOpen('date')} />
      <Row title={t('compose.later.time')} value={format(value, 'p', { locale })} onPress={() => setOpen('time')} />
      {open && (
        <DateTimePicker
          value={value}
          mode={open}
          minimumDate={minimum}
          accentColor={theme.primary}
          onValueChange={(_, date) => {
            setOpen(undefined);
            onChange(date);
          }}
          onDismiss={() => setOpen(undefined)}
        />
      )}
    </>
  );
}
