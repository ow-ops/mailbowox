import { DEFAULT_GATEWAY_HOST, normalizeGateway, validGateway } from '@/vault/form';

jest.mock('@/push/config', () => ({ GATEWAY_URL: 'https://gateway.example.com' }));

describe('gateway address', () => {
  it('falls back to the built-in gateway when left empty', () => {
    expect(DEFAULT_GATEWAY_HOST).toBe('gateway.example.com');
    expect(validGateway('  ')).toBe(true);
    expect(normalizeGateway('  ')).toBe('https://gateway.example.com');
  });

  it('takes a bare host as https', () => {
    expect(validGateway('sync.example.org')).toBe(true);
    expect(validGateway('localhost:8080/')).toBe(true);
    expect(normalizeGateway(' sync.example.org/ ')).toBe('https://sync.example.org');
  });

  it('keeps an explicit scheme', () => {
    expect(normalizeGateway('http://localhost:8080//')).toBe('http://localhost:8080');
    expect(normalizeGateway('HTTPS://Sync.example.org')).toBe('HTTPS://Sync.example.org');
  });

  it('rejects an address with no host', () => {
    expect(validGateway('/vault')).toBe(false);
    expect(validGateway('https://')).toBe(false);
    expect(validGateway('sync example.org')).toBe(false);
  });
});
