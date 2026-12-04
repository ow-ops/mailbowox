import { getPrefs, setPref } from '@/prefs/store';

export const isBlocked = (email: string) => getPrefs().blockedSenders.includes(email.toLowerCase());

export function block(email: string) {
  if (!isBlocked(email)) setPref('blockedSenders', [...getPrefs().blockedSenders, email.toLowerCase()]);
}

export function unblock(emails: string[]) {
  const unblocked = new Set(emails.map((email) => email.toLowerCase()));
  setPref(
    'blockedSenders',
    getPrefs().blockedSenders.filter((email) => !unblocked.has(email)),
  );
}
