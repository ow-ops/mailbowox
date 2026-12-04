import { sha256 } from '@noble/hashes/sha2.js';
import { utf8ToBytes } from '@noble/hashes/utils.js';

import { redirectSystemPath } from '@/app/+native-intent';
import { base64url } from '@/utils/text';

const mockSecrets = new Map<string, string>();
const mockOpen = jest.fn();
const mockInvoke = jest.fn();
let mockShell = false;

jest.mock('@/accounts/secrets', () => ({
  getPassword: async (id: string) => mockSecrets.get(id) ?? null,
  setPassword: async (id: string, value: string) => void mockSecrets.set(id, value),
}));
jest.mock('expo-web-browser', () => ({ openAuthSessionAsync: (...args: unknown[]) => mockOpen(...args) }));
jest.mock('@/utils/desktop', () => ({
  get invoke() {
    return mockShell ? mockInvoke : undefined;
  },
}));
jest.mock('@/i18n', () => ({ t: (key: string) => key }));

const fetchMock = jest.fn();

const answer = (body: object) => ({ json: async () => body });
const sentForm = (call = 0) => new URLSearchParams(fetchMock.mock.calls[call][1].body as string);

function load({ clientId = 'client', os }: { clientId?: string | null; os?: 'web' } = {}) {
  jest.resetModules();
  if (clientId) process.env.EXPO_PUBLIC_MICROSOFT_CLIENT_ID = clientId;
  else delete process.env.EXPO_PUBLIC_MICROSOFT_CLIENT_ID;
  if (os) jest.replaceProperty(jest.requireActual<typeof import('react-native')>('react-native').Platform, 'OS', os);
  const oauth = jest.requireActual<typeof import('@/accounts/oauth')>('@/accounts/oauth');
  // Expo's runtime installs its own fetch as modules load.
  Object.defineProperty(globalThis, 'fetch', { value: fetchMock, configurable: true, writable: true });
  return oauth;
}

// The provider's page: sends the browser back with a code and the state it was given.
function providerAnswers(params: (state: string) => Record<string, string>) {
  mockOpen.mockImplementation(async (url: string, redirect: string) => {
    const state = new URL(url).searchParams.get('state') ?? '';
    return { type: 'success', url: `${redirect}?${new URLSearchParams(params(state))}` };
  });
}

afterEach(() => jest.restoreAllMocks());

beforeEach(() => {
  mockSecrets.clear();
  mockOpen.mockReset();
  mockInvoke.mockReset();
  fetchMock.mockReset();
  mockShell = false;
});

describe('OAuth sign-in', () => {
  it('exchanges the code the provider sends back with the verifier its challenge was made from', async () => {
    const oauth = load();
    providerAnswers((state) => ({ code: 'the-code', state }));
    fetchMock.mockResolvedValue(answer({ access_token: 'access', refresh_token: 'refresh', expires_in: 3600 }));

    const tokens = await oauth.signIn('microsoft', 'me@outlook.com');

    expect(tokens).toMatchObject({ accessToken: 'access', refreshToken: 'refresh' });
    const asked = new URL(mockOpen.mock.calls[0][0]).searchParams;
    expect(asked.get('login_hint')).toBe('me@outlook.com');
    expect(asked.get('redirect_uri')).toBe('mailbowox://oauth');
    expect(asked.get('code_challenge_method')).toBe('S256');
    const form = sentForm();
    expect(form.get('grant_type')).toBe('authorization_code');
    expect(form.get('code')).toBe('the-code');
    expect(form.get('client_id')).toBe('client');
    expect(base64url(sha256(utf8ToBytes(form.get('code_verifier') ?? '')))).toBe(asked.get('code_challenge'));
  });

  it('refuses an answer carrying another state', async () => {
    const oauth = load();
    providerAnswers(() => ({ code: 'the-code', state: 'forged' }));

    await expect(oauth.signIn('microsoft', 'me@outlook.com')).rejects.toThrow('accounts.oauth.errors.failed');
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it('gives nothing when the user closes the page or declines', async () => {
    const oauth = load();
    mockOpen.mockResolvedValue({ type: 'cancel' });
    expect(await oauth.signIn('microsoft', 'me@outlook.com')).toBeNull();

    providerAnswers((state) => ({ error: 'access_denied', state }));
    expect(await oauth.signIn('microsoft', 'me@outlook.com')).toBeNull();
  });

  it('goes through the desktop shell, which picks the redirect and posts the token request', async () => {
    mockShell = true;
    const oauth = load({ os: 'web' });
    mockInvoke.mockImplementation(async (command: string, args: { url: string }) => {
      if (command === 'oauth_authorize') {
        const state = new URL(args.url).searchParams.get('state');
        return { redirectUri: 'http://127.0.0.1:4321', callback: `http://127.0.0.1:4321/?code=c&state=${state}` };
      }
      return { access_token: 'access', refresh_token: 'refresh', expires_in: 3600 };
    });

    expect(oauth.canSignIn('microsoft')).toBe(true);
    await oauth.signIn('microsoft', 'me@outlook.com');

    expect(new URL(mockInvoke.mock.calls[0][1].url).searchParams.has('redirect_uri')).toBe(false);
    expect(mockInvoke).toHaveBeenLastCalledWith('oauth_token', {
      url: 'https://login.microsoftonline.com/common/oauth2/v2.0/token',
      form: expect.objectContaining({ code: 'c', redirect_uri: 'http://127.0.0.1:4321' }),
    });
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it('is offered with a client ID, and not in a browser', () => {
    expect(load({ clientId: null }).canSignIn('microsoft')).toBe(false);
    expect(load({ os: 'web' }).canSignIn('microsoft')).toBe(false);
  });
});

describe('access tokens', () => {
  it('renews from the refresh token once, keeps the new refresh token and reuses the access token', async () => {
    const oauth = load();
    mockSecrets.set('a1', 'refresh-1');
    fetchMock.mockResolvedValue(answer({ access_token: 'access', refresh_token: 'refresh-2', expires_in: 3600 }));

    const [first, second] = await Promise.all([oauth.accessToken('a1', 'microsoft'), oauth.accessToken('a1', 'microsoft')]);
    expect([first, second]).toEqual(['access', 'access']);
    expect(await oauth.accessToken('a1', 'microsoft')).toBe('access');

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(sentForm().get('refresh_token')).toBe('refresh-1');
    expect(mockSecrets.get('a1')).toBe('refresh-2');
  });

  it('renews one that is about to expire, and one the server refused', async () => {
    const oauth = load();
    mockSecrets.set('a1', 'refresh');
    oauth.rememberToken('a1', { accessToken: 'old', expiresAt: Date.now() + 60_000 });
    fetchMock.mockResolvedValue(answer({ access_token: 'new', expires_in: 3600 }));
    expect(await oauth.accessToken('a1', 'microsoft')).toBe('new');

    oauth.forgetToken('a1');
    fetchMock.mockResolvedValue(answer({ access_token: 'newer', expires_in: 3600 }));
    expect(await oauth.accessToken('a1', 'microsoft')).toBe('newer');
    expect(mockSecrets.get('a1')).toBe('refresh');
  });

  it('asks to sign in again when the refresh token stopped working', async () => {
    const oauth = load();
    mockSecrets.set('a1', 'revoked');
    fetchMock.mockResolvedValue(answer({ error: 'invalid_grant', error_description: 'AADSTS70000' }));

    await expect(oauth.accessToken('a1', 'microsoft')).rejects.toMatchObject({
      tag: 'SignIn',
      message: 'accounts.oauth.errors.expired',
    });
  });

  it('explains why a browser has none', async () => {
    const oauth = load({ os: 'web' });
    mockSecrets.set('a1', 'refresh');

    await expect(oauth.accessToken('a1', 'microsoft')).rejects.toThrow('accounts.oauth.notInBrowser');
    expect(fetchMock).not.toHaveBeenCalled();
  });
});

describe('the OAuth redirect', () => {
  it('opens no page, while other links still do', () => {
    expect(redirectSystemPath({ path: 'mailbowox://oauth?code=c&state=s', initial: false })).toBeNull();
    expect(redirectSystemPath({ path: '/oauth?code=c', initial: false })).toBeNull();
    expect(redirectSystemPath({ path: 'mailbowox://theme?css=x', initial: true })).toBe('mailbowox://theme?css=x');
  });
});
