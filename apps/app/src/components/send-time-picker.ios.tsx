import { DateTimePicker } from '@expo/ui/community/datetime-picker';

import type { SendTimePickerProps } from '@/components/send-time-picker';
import { useTheme } from '@/hooks/use-theme';

export function SendTimePicker({ value, minimum, onChange }: SendTimePickerProps) {
  const theme = useTheme();
  return (
    <DateTimePicker
      value={value}
      mode="datetime"
      display="compact"
      minimumDate={minimum}
      accentColor={theme.primary}
      onValueChange={(_, date) => onChange(date)}
    />
  );
}
