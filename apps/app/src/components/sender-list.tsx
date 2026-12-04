import { router } from 'expo-router';

import { Row, Section, SettingsScreen } from '@/components/settings';
import { setPref, usePref } from '@/prefs/store';

type Props = { pref: 'remoteSenders' | 'blockedSenders'; title: string; hint: string; action: string };

// A list of addresses from settings, each taken off it by choosing it.
export function SenderList({ pref, title, hint, action }: Props) {
  const senders = usePref(pref);

  const remove = (email: string) => {
    const rest = senders.filter((other) => other !== email);
    setPref(pref, rest);
    if (rest.length === 0) router.back();
  };

  return (
    <SettingsScreen title={title}>
      <Section footer={hint}>
        {senders.map((email) => (
          <Row key={email} title={email} detail={action} onPress={() => remove(email)} />
        ))}
      </Section>
    </SettingsScreen>
  );
}
