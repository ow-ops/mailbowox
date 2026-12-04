import { useLocalSearchParams } from 'expo-router';

import { useLicenses } from '@/about/licenses';
import { SettingsScreen } from '@/components/settings';
import { ThemedText } from '@/components/themed-text';

export default function LicenseScreen() {
  const { index } = useLocalSearchParams<{ index: string }>();
  const licenses = useLicenses().data;
  const item = licenses?.packages[Number(index)];
  if (!item || item.text === null) return null;
  return (
    <SettingsScreen title={item.name}>
      <ThemedText type="meta" selectable>
        {licenses.texts[item.text]}
      </ThemedText>
    </SettingsScreen>
  );
}
