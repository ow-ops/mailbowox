import { useQuery } from '@tanstack/react-query';

// Loaded on first use: the file is large, and only these screens need it.
export const useLicenses = () =>
  useQuery({
    queryKey: ['licenses'],
    queryFn: async () => (await import('@/licenses.json')).default,
    staleTime: Infinity,
  });
