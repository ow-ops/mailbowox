// The OAuth redirect (src/accounts/oauth.ts) is the provider's answer to the sign-in page, which the auth
// session reads; on Android the router sees it too, and has no page for it.
export function redirectSystemPath({ path }: { path: string; initial: boolean }) {
  return /^([a-z][\w.+-]*:)?\/*oauth([/?]|$)/i.test(path) ? null : path;
}
