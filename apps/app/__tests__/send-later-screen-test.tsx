import { fireEvent, render, screen } from '@testing-library/react-native';
import { router } from 'expo-router';

import SendLaterScreen from '@/app/send-later';
import { askSendTime } from '@/mail/send-later';

jest.mock('expo-router', () => jest.requireActual('../jest/expo-router'));
jest.mock('@/core', () => ({ core: {} }));
jest.mock('@/encryption/keys', () => ({}));
jest.mock('@/mail/store', () => ({}));
jest.mock('@/mail/sync', () => ({}));
jest.mock('@/mail/session', () => ({}));
jest.mock('@/mail/outbox', () => ({}));
jest.mock('@/mail/send', () => ({}));
jest.mock('@/accounts/store', () => ({ useAccounts: () => [] }));

// Wednesday 2 December 2026, 10:00 local time.
const WEDNESDAY = new Date(2026, 11, 2, 10);
const seconds = (date: Date) => date.getTime() / 1000;

beforeEach(() => {
  jest.useFakeTimers({ now: WEDNESDAY });
});

afterEach(() => {
  jest.useRealTimers();
});

it('offers this evening, tomorrow morning and Monday morning, and hands the one picked to the composer', async () => {
  const picked = jest.fn();
  askSendTime(picked);
  expect(router.push).toHaveBeenCalledWith('/send-later');
  await render(<SendLaterScreen />);

  expect(screen.getByText('This evening')).toBeOnTheScreen();
  expect(screen.getByText('Monday morning')).toBeOnTheScreen();
  await fireEvent.press(screen.getByText('Tomorrow morning'));

  expect(router.back).toHaveBeenCalled();
  expect(picked).toHaveBeenCalledWith(seconds(new Date(2026, 11, 3, 8)));
});

it('leaves this evening out once the afternoon is over', async () => {
  jest.setSystemTime(new Date(2026, 11, 2, 18));
  await render(<SendLaterScreen />);

  expect(screen.queryByText('This evening')).toBeNull();
  expect(screen.getByText('Tomorrow morning')).toBeOnTheScreen();
});
