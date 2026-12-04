import { useEffect } from 'react';

import { subscribeAccounts } from '@/accounts/store';
import { watchDesktopInboxes } from '@/mail/new-mail';
import { usePref } from '@/prefs/store';

// Web has no push. The desktop shell watches the inboxes itself, so it is handed them at start and whenever the
// accounts or the blocked senders change.
export function usePushSync(enabled: boolean) {
  const blocked = usePref('blockedSenders');
  useEffect(() => {
    if (!enabled) return;
    void watchDesktopInboxes();
    return subscribeAccounts(() => void watchDesktopInboxes());
  }, [enabled, blocked]);
}
