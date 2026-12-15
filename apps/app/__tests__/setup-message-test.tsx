import { fireEvent, screen } from '@testing-library/react-native';
import { router } from 'expo-router';

import EncryptionScreen from '@/app/encryption';
import KeyImportScreen from '@/app/key-import';
import { setAutocrypt } from '@/accounts/store';
import { core, type Key } from '@/core';
import { addOwnKeys } from '@/encryption/keys';
import { renderWithQueries } from '../jest/render';

const CODE = '1742-0185-6197-1303-7016-8412-3581-4441-0597';
const PGP: Key = { armored: '-----BEGIN PGP PRIVATE KEY BLOCK-----', fingerprint: 'OWN', userIds: [], emails: [], createdAt: 0, postQuantum: false };
const mockAccount = { id: 'a', email: 'me@example.org', displayName: 'Me', autocrypt: 'mutual' };
const mockOwnKeys: Key[] = [];
const mockSession = { findSetupMessage: jest.fn() };

jest.mock('expo-router', () => ({
  ...jest.requireActual('../jest/expo-router'),
  useLocalSearchParams: () => ({ account: 'a' }),
}));
jest.mock('@/accounts/store', () => ({
  getAccount: () => mockAccount,
  useAccounts: () => [mockAccount],
  accountConfig: async () => ({ email: mockAccount.email }),
  setAutocrypt: jest.fn(),
}));
jest.mock('@/encryption/keys', () => ({
  ...jest.requireActual('@/encryption/keys'),
  useOwnKeys: () => mockOwnKeys,
  addOwnKeys: jest.fn(),
  secretKeysOf: async () => ['own secret'],
}));
jest.mock('@/encryption/public-keys', () => ({ usePublicKeys: () => ({ data: [] }), publicHalf: (key: Key) => key }));
jest.mock('@/mail/session', () => ({ withSession: (_account: string, run: (s: unknown) => unknown) => run(mockSession) }));
jest.mock('@/utils/dialog', () => ({ confirmAction: (_title: string, _action: string, run: () => void) => run() }));
jest.mock('@/core', () => ({ core: { sendSetupMessage: jest.fn(), importSetupMessage: jest.fn() } }));

beforeEach(() => {
  jest.clearAllMocks();
  mockOwnKeys.length = 0;
});

it('sends your key to your inbox and shows the code once, until you are done', async () => {
  mockOwnKeys.push(PGP);
  jest.mocked(core.sendSetupMessage).mockResolvedValue(CODE);
  await renderWithQueries(<EncryptionScreen />);

  await fireEvent.press(screen.getByText('Send Autocrypt Setup Message'));

  expect(core.sendSetupMessage).toHaveBeenCalledWith({ email: 'me@example.org' }, { secret: ['own secret'], public: [] }, 'mutual');
  expect(await screen.findByText('1742-0185-6197-\n1303-7016-8412-\n3581-4441-0597')).toBeOnTheScreen();
  await fireEvent.press(screen.getByText('Done'));
  expect(screen.queryByText(/1742-0185/)).toBeNull();
});

it('shows no code when the message could not be sent', async () => {
  mockOwnKeys.push(PGP);
  jest.mocked(core.sendSetupMessage).mockRejectedValue(new Error('connection refused'));
  await renderWithQueries(<EncryptionScreen />);

  await fireEvent.press(screen.getByText('Send Autocrypt Setup Message'));

  expect(core.sendSetupMessage).toHaveBeenCalled();
  expect(screen.queryByText('Setup Code')).toBeNull();
});

it('takes the key of the setup message in your inbox with its code, and its preference', async () => {
  const raw = new ArrayBuffer(1);
  mockSession.findSetupMessage.mockResolvedValueOnce(undefined).mockResolvedValue({ raw, numeric: true, begin: '17' });
  jest
    .mocked(core.importSetupMessage)
    .mockImplementationOnce(() => {
      throw Object.assign(new Error('the code does not open it'), { tag: 'Auth' });
    })
    .mockReturnValue({ keys: [PGP], prefer: 'mutual' });
  await renderWithQueries(<KeyImportScreen />);

  await fireEvent.press(screen.getByText('Use an Autocrypt Setup Message'));
  expect(await screen.findByText('No Autocrypt Setup Message from me@example.org in the inbox yet.')).toBeOnTheScreen();
  await fireEvent.press(screen.getByText('Use an Autocrypt Setup Message'));

  const field = await screen.findByLabelText('Setup Code');
  expect(field.props.value).toBe('17');
  await fireEvent.changeText(field, '1742 0185 6197 1303 7016 8412 3581 4441 0598');
  await fireEvent.press(screen.getByText('Import'));
  expect(await screen.findByText("This code doesn't open the message.")).toBeOnTheScreen();

  await fireEvent.changeText(field, CODE);
  await fireEvent.press(screen.getByText('Import'));
  expect(core.importSetupMessage).toHaveBeenLastCalledWith(raw, 'me@example.org', CODE);
  expect(addOwnKeys).toHaveBeenCalledWith('me@example.org', [PGP]);
  expect(setAutocrypt).toHaveBeenCalledWith('a', 'mutual');
  expect(router.back).toHaveBeenCalled();
});

it('offers no setup message to an account that has an OpenPGP key', async () => {
  mockOwnKeys.push(PGP);
  await renderWithQueries(<KeyImportScreen />);

  expect(screen.queryByText('Use an Autocrypt Setup Message')).toBeNull();
});
