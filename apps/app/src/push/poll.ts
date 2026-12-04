import * as BackgroundTask from 'expo-background-task';
import * as Notifications from 'expo-notifications';
import * as TaskManager from 'expo-task-manager';
import { Platform } from 'react-native';

import { getAccounts } from '@/accounts/store';
import { t } from '@/i18n';
import { addressName } from '@/mail/address';
import { markNotifyNewMail, notifiesNewMail } from '@/mail/new-mail';
import { withSession } from '@/mail/session';
import { syncInbox } from '@/mail/sync';

import { ANDROID_CHANNEL } from './config';
import { accountHash } from './payload';
import { isPushOn } from './register';

// Without push, the system wakes the app now and then (every 15 minutes at best on Android, less often on
// iOS) to sync each inbox and tell of new mail itself. Nothing leaves the device but the IMAP connection.
const POLL_TASK = 'mailbowox-poll';

const polled = () => getAccounts().filter(({ id }) => notifiesNewMail(id) && !isPushOn(id));

TaskManager.defineTask(POLL_TASK, async () => {
  for (const account of polled()) {
    const arrived = await withSession(account.id, (s) => syncInbox(s, account.id)).catch(() => []);
    for (const message of arrived) {
      const sender = message.from[0];
      await Notifications.scheduleNotificationAsync({
        content: {
          title: sender ? addressName(sender) : account.displayName || account.email,
          body: message.subject || t('settings.notifications.newMail'),
          // Taps find the account by this hash, as they do for push.
          data: { account: await accountHash(account.email) },
        },
        trigger: Platform.OS === 'android' ? { channelId: ANDROID_CHANNEL } : null,
      });
    }
  }
  return BackgroundTask.BackgroundTaskResult.Success;
});

async function schedule() {
  if (polled().length) await BackgroundTask.registerTaskAsync(POLL_TASK, { minimumInterval: 15 });
  else if (await TaskManager.isTaskRegisteredAsync(POLL_TASK)) await BackgroundTask.unregisterTaskAsync(POLL_TASK);
}

export async function setCheckInBackground(account: string, on: boolean) {
  if (on && !(await Notifications.requestPermissionsAsync()).granted) {
    throw new Error(t('settings.notifications.denied'));
  }
  markNotifyNewMail(account, on);
  await schedule();
}
