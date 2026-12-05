import { format, parse } from 'date-fns';
import { useTranslation } from 'react-i18next';
import { StyleSheet, View } from 'react-native';

import type { SendTimePickerProps } from '@/components/send-time-picker';
import { ThemedText } from '@/components/themed-text';
import { BorderWidth, Radius, Spacing } from '@/constants/theme';
import { useTheme } from '@/hooks/use-theme';

// The browser's own date and time fields, in local time.
export function SendTimePicker({ value, minimum, onChange }: SendTimePickerProps) {
  const { t } = useTranslation();
  const theme = useTheme();
  const field = { color: theme.heading, backgroundColor: theme.surface, borderColor: theme.border };
  const change = (date: string, time: string) => {
    const picked = parse(`${date} ${time}`, 'yyyy-MM-dd HH:mm', value);
    if (!Number.isNaN(picked.getTime())) onChange(picked);
  };
  const date = format(value, 'yyyy-MM-dd');
  const time = format(value, 'HH:mm');
  return (
    <View style={styles.fields}>
      <ThemedText type="label">{t('compose.later.date')}</ThemedText>
      <input
        type="date"
        aria-label={t('compose.later.date')}
        value={date}
        min={format(minimum, 'yyyy-MM-dd')}
        onChange={(event) => change(event.target.value, time)}
        style={{ ...webField, ...field }}
      />
      <ThemedText type="label">{t('compose.later.time')}</ThemedText>
      <input
        type="time"
        aria-label={t('compose.later.time')}
        value={time}
        onChange={(event) => change(date, event.target.value)}
        style={{ ...webField, ...field }}
      />
    </View>
  );
}

const webField = { font: 'inherit', padding: Spacing.two, borderRadius: Radius.sm, borderWidth: BorderWidth.input, borderStyle: 'solid' };

const styles = StyleSheet.create({
  fields: { gap: Spacing.two },
});
