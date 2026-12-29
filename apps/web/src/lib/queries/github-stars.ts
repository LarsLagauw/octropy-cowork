import { queryOptions, useQuery } from '@tanstack/solid-query';
import { getCoworkGithubStars } from '../service-clients/service-github-public/client';

const githubStarsQueryOptions = queryOptions({
  queryKey: ['public', 'github', 'LarsLagauw/octropy-cowork', 'stars'],
  queryFn: ({ signal }) => getCoworkGithubStars(signal),
  staleTime: 60 * 60 * 1000,
  gcTime: 24 * 60 * 60 * 1000,
  retry: 1,
  throwOnError: false,
});

/** Shared across onboarding mounts; this public request needs no sign-in. */
export function useGithubStarsQuery() {
  return useQuery(() => githubStarsQueryOptions);
}
