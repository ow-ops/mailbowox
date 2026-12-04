import { sha256 } from '@noble/hashes/sha2.js';
import { utf8ToBytes } from '@noble/hashes/utils.js';
import { getRandomBytes } from 'expo-crypto';
import { openAuthSessionAsync } from 'expo-web-browser';
import { Platform } from 'react-native';

import type { OAuthProvider } from '@/core';
import { t } from '@/i18n';
import { invoke } from '@/utils/desktop';
import { base64url } from '@/utils/text';

import { getPassword, setPassword } from './secrets';

type Provider = {
  // Undefined where this build can't sign in with the provider.
  clientId: string | undefined;
  clientSecret?: string;
  // The phone apps' redirect. The desktop shell redirects to a loopback address of its own.
  redirect: string;
  authorize: string;
  token: string;
  scope: string;
  query?: Record<string, string>;
};

// Google has a client for each platform, and sends the phones back to its reversed ID.
const GOOGLE_CLIENTS = {
  ios: '103428046410-dc1iorch1tqtr7794t7m5jdbhq3mssk9.apps.googleusercontent.com',
  android: '103428046410-08jtbtsolj65fndcimcuj3n8aeprj8eh.apps.googleusercontent.com',
  desktop: '103428046410-rbf2r8hv906mug41j0ucmonu14aedm0s.apps.googleusercontent.com',
};
// Google's desktop clients send a secret too, though every copy of the app holds it.
const GOOGLE_DESKTOP_SECRET = process.env.EXPO_PUBLIC_GOOGLE_DESKTOP_CLIENT_SECRET;
const googleClient = invoke ? GOOGLE_CLIENTS.desktop : Platform.OS === 'android' ? GOOGLE_CLIENTS.android : GOOGLE_CLIENTS.ios;

const PROVIDERS: Record<OAuthProvider, Provider> = {
  microsoft: {
    clientId: 'd67b8a3e-e775-4236-b425-9bac98b3b677',
    redirect: 'mailbowox://oauth',
    authorize: 'https://login.microsoftonline.com/common/oauth2/v2.0/authorize',
    token: 'https://login.microsoftonline.com/common/oauth2/v2.0/token',
    scope: 'offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send',
  },
  google: {
    clientId: invoke && !GOOGLE_DESKTOP_SECRET ? undefined : googleClient,
    clientSecret: invoke ? GOOGLE_DESKTOP_SECRET : undefined,
    redirect: `${googleClient.split('.').reverse().join('.')}:/oauth`,
    authorize: 'https://accounts.google.com/o/oauth2/v2/auth',
    token: 'https://oauth2.googleapis.com/token',
    scope: 'https://mail.google.com/',
    // A refresh token only comes with offline access, and only from the consent page.
    query: { access_type: 'offline', prompt: 'consent' },
  },
};

// Renewed this long before it expires, so a connection opened with it still gets to log in.
const MARGIN_MS = 5 * 60_000;

// Not in a browser: Microsoft ends a web page's sign-in after a day.
export const canSignIn = (provider: OAuthProvider) =>
  !!PROVIDERS[provider].clientId && (Platform.OS !== 'web' || !!invoke);

export const whyNoSignIn = (provider: OAuthProvider) =>
  t(Platform.OS === 'web' && !invoke ? 'accounts.oauth.notInBrowser' : 'accounts.oauth.unavailable', {
    provider: t(`accounts.oauth.provider.${provider}`),
  });

export type Tokens = { refreshToken: string; accessToken: string; expiresAt: number };

type TokenResponse = {
  access_token?: string;
  refresh_token?: string;
  expires_in?: number;
  error?: string;
  error_description?: string;
};

// Tagged like the core's errors, so screens explain it with the others.
const signInAgain = (detail?: string) =>
  Object.assign(new Error(detail ?? t('accounts.oauth.errors.expired')), { tag: 'SignIn' });

async function requestToken(provider: Provider, grant: Record<string, string>) {
  const form = {
    client_id: provider.clientId ?? '',
    ...(provider.clientSecret && { client_secret: provider.clientSecret }),
    scope: provider.scope,
    ...grant,
  };
  // The desktop shell posts it: Microsoft only answers a web page's token request for browser apps.
  const response = invoke
    ? await invoke<TokenResponse>('oauth_token', { url: provider.token, form })
    : ((await (
        await fetch(provider.token, {
          method: 'POST',
          headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
          body: new URLSearchParams(form).toString(),
        })
      ).json()) as TokenResponse);
  if (!response.access_token) {
    // Google ties a refresh token to the client it was issued to, so one synced from another platform is refused.
    if (response.error === 'invalid_grant' || response.error === 'unauthorized_client') throw signInAgain();
    throw new Error(response.error_description ?? response.error ?? t('accounts.oauth.errors.failed'));
  }
  return {
    accessToken: response.access_token,
    refreshToken: response.refresh_token,
    expiresAt: Date.now() + (response.expires_in ?? 3600) * 1000,
  };
}

async function authorize(url: string, redirect: string): Promise<{ redirectUri: string; callback: string } | null> {
  if (invoke) return invoke('oauth_authorize', { url, done: t('accounts.oauth.done') });
  const result = await openAuthSessionAsync(`${url}&redirect_uri=${encodeURIComponent(redirect)}`, redirect);
  return result.type === 'success' ? { redirectUri: redirect, callback: result.url } : null;
}

// Null when the user closed the provider's page or declined.
export async function signIn(provider: OAuthProvider, email: string): Promise<Tokens | null> {
  const config = PROVIDERS[provider];
  const verifier = base64url(getRandomBytes(32));
  const state = base64url(getRandomBytes(16));
  const query = new URLSearchParams({
    client_id: config.clientId ?? '',
    response_type: 'code',
    scope: config.scope,
    login_hint: email,
    state,
    code_challenge: base64url(sha256(utf8ToBytes(verifier))),
    code_challenge_method: 'S256',
    ...config.query,
  });
  const redirect = await authorize(`${config.authorize}?${query}`, config.redirect);
  if (!redirect) return null;
  const answer = new URL(redirect.callback).searchParams;
  if (answer.get('state') !== state) throw new Error(t('accounts.oauth.errors.failed'));
  const code = answer.get('code');
  if (!code) {
    if (answer.get('error') === 'access_denied') return null;
    throw new Error(answer.get('error_description') ?? t('accounts.oauth.errors.failed'));
  }
  const tokens = await requestToken(config, {
    grant_type: 'authorization_code',
    code,
    redirect_uri: redirect.redirectUri,
    code_verifier: verifier,
  });
  const { refreshToken } = tokens;
  if (!refreshToken) throw new Error(t('accounts.oauth.errors.failed'));
  return { ...tokens, refreshToken };
}

const cached = new Map<string, { accessToken: string; expiresAt: number }>();
const refreshing = new Map<string, Promise<string>>();

export function rememberToken(accountId: string, tokens: Pick<Tokens, 'accessToken' | 'expiresAt'>) {
  cached.set(accountId, { accessToken: tokens.accessToken, expiresAt: tokens.expiresAt });
}

export const forgetToken = (accountId: string) => cached.delete(accountId);

export function renewsAt(accountId: string) {
  const hit = cached.get(accountId);
  return hit && hit.expiresAt - MARGIN_MS;
}

export function accessToken(accountId: string, provider: OAuthProvider): Promise<string> {
  const hit = cached.get(accountId);
  if (hit && hit.expiresAt - MARGIN_MS > Date.now()) return Promise.resolve(hit.accessToken);
  // A vault synced into a browser brings the account along; its token would only be refused there.
  if (!canSignIn(provider)) return Promise.reject(new Error(whyNoSignIn(provider)));
  const pending = refreshing.get(accountId);
  if (pending) return pending;
  const refresh = (async () => {
    const refreshToken = await getPassword(accountId);
    if (!refreshToken) throw signInAgain();
    const tokens = await requestToken(PROVIDERS[provider], { grant_type: 'refresh_token', refresh_token: refreshToken });
    // Microsoft hands out a new refresh token each time; the old one keeps working until it expires.
    if (tokens.refreshToken) await setPassword(accountId, tokens.refreshToken);
    rememberToken(accountId, tokens);
    return tokens.accessToken;
  })();
  refreshing.set(accountId, refresh);
  return refresh.finally(() => refreshing.delete(accountId));
}
