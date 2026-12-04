import { FlashList } from '@shopify/flash-list';
import { router, Stack } from 'expo-router';
import { useTranslation } from 'react-i18next';
import { StyleSheet, View } from 'react-native';

import { useLicenses } from '@/about/licenses';
import { Row } from '@/components/settings';
import { ThemedText } from '@/components/themed-text';
import { ColumnWidth, Spacing } from '@/constants/theme';
import { useTheme } from '@/hooks/use-theme';

export default function LicensesScreen() {
  const { t } = useTranslation();
  const theme = useTheme();
  const packages = useLicenses().data?.packages ?? [];
  return (
    <View style={[styles.screen, { backgroundColor: theme.page }]}>
      <Stack.Screen options={{ title: t('settings.about.licenses') }} />
      <View style={styles.column}>
        <FlashList
          data={packages}
          keyExtractor={(item) => `${item.name}@${item.version}`}
          renderItem={({ item, index }) => (
            <Row
              title={item.name}
              detail={`${item.version} · ${item.license}`}
              chevron={item.text !== null}
              onPress={item.text === null ? undefined : () => router.push({ pathname: '/license', params: { index } })}
            />
          )}
          ListHeaderComponent={
            <ThemedText type="meta" style={styles.hint}>
              {t('settings.about.licensesHint')}
            </ThemedText>
          }
          contentInsetAdjustmentBehavior="automatic"
        />
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  screen: { flex: 1, alignItems: 'center' },
  column: { flex: 1, width: '100%', maxWidth: ColumnWidth },
  hint: { padding: Spacing.three },
});
