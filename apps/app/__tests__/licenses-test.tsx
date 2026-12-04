import { screen } from '@testing-library/react-native';

import LicenseScreen from '@/app/license';
import licenses from '@/licenses.json';
import { renderWithQueries } from '../jest/render';

const mockTrackerList = licenses.packages.findIndex((item) => item.name.startsWith('MailTrackerBlocker'));

jest.mock('expo-router', () => ({
  ...jest.requireActual('../jest/expo-router'),
  useLocalSearchParams: () => ({ index: String(mockTrackerList) }),
}));
// Jest runs without the flag Node needs for import().
jest.mock('@/about/licenses', () => {
  const { useQuery } = jest.requireActual('@tanstack/react-query');
  return { useLicenses: () => useQuery({ queryKey: ['licenses'], queryFn: async () => require('@/licenses.json') }) };
});

it('shows the notice the BSD licence of the tracker list asks to be reproduced', async () => {
  await renderWithQueries(<LicenseScreen />);

  expect(await screen.findByText(/Copyright \(c\) 2020, Aaron Lee/)).toBeTruthy();
});
