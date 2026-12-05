import { differenceInCalendarDays, format, isSameDay, isSameYear } from 'date-fns';

import { dateLocale, t } from '@/i18n';

export function listTime(seconds: number, now = new Date()) {
  const date = new Date(seconds * 1000);
  const locale = dateLocale();
  if (isSameDay(date, now)) return format(date, 'p', { locale });
  if (differenceInCalendarDays(now, date) < 7) return format(date, 'EEE', { locale });
  return format(date, isSameYear(date, now) ? t('common.time.dayMonth') : 'P', { locale });
}


// A time to come: today's by its time alone, this week's with its weekday, a later one with its date.
export function laterTime(seconds: number, now = new Date()) {
  const date = new Date(seconds * 1000);
  const locale = dateLocale();
  if (isSameDay(date, now)) return format(date, 'p', { locale });
  return format(date, differenceInCalendarDays(date, now) < 7 ? 'EEEE p' : 'PP p', { locale });
}

export const fullTime = (seconds: number) => format(new Date(seconds * 1000), 'PPPp', { locale: dateLocale() });
