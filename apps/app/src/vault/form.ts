import { GATEWAY_URL } from '@/push/config';

export const MIN_PASSPHRASE = 12;

const SCHEME = /^https?:\/\//i;

export const DEFAULT_GATEWAY_HOST = GATEWAY_URL?.replace(SCHEME, '') ?? '';

export const validGateway = (url: string) =>
  url.trim() === '' ? DEFAULT_GATEWAY_HOST !== '' : /^(https?:\/\/)?[^\s/:]+(:\d+)?(\/\S*)?$/i.test(url.trim());

export const normalizeGateway = (url: string) => {
  const address = url.trim() || (GATEWAY_URL ?? '');
  return (SCHEME.test(address) ? address : `https://${address}`).replace(/\/+$/, '');
};
