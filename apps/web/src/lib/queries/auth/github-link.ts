import { throwOnErr } from '@core/util/result';
import { queryClient } from '@queries/client';
import { authServiceClient } from '@service-auth/client';
import { useMutation, useQuery } from '@tanstack/solid-query';
import { connectorKeys } from '../connectors/keys';
import { authKeys } from './keys';

const GITHUB_LINK_STATUS_STALE_TIME = 5 * 60 * 1000;

export type GithubLinkStatus =
  | 'linked'
  | 'unlinked'
  | 'reauthentication_required';

export type GithubLink = {
  status: GithubLinkStatus;
  /** Linked account identity, when the auth service exposes it. */
  username?: string;
  userId?: string;
};

type UseGithubLinkStatusQueryOptions = {
  enabled?: boolean | (() => boolean);
  refetchInterval?: number;
  refetchOnMount?: 'always';
  retryOnMount?: boolean;
};

/** There is no GitHub connection in this app, so nothing is asked. */
export async function fetchGithubLinkStatus(): Promise<GithubLink> {
  return { status: 'unlinked' };
}

export function githubLinkStatusQueryOptions() {
  return {
    queryKey: authKeys.githubLinkStatus.queryKey,
    queryFn: fetchGithubLinkStatus,
    staleTime: GITHUB_LINK_STATUS_STALE_TIME,
    refetchOnWindowFocus: 'always' as const,
  };
}

export function useGithubLinkStatusQuery(
  options?: UseGithubLinkStatusQueryOptions
) {
  return useQuery(() => {
    const enabled =
      typeof options?.enabled === 'function'
        ? options.enabled()
        : (options?.enabled ?? true);

    return {
      ...githubLinkStatusQueryOptions(),
      enabled,
      refetchInterval: options?.refetchInterval,
      refetchOnMount: options?.refetchOnMount,
      retryOnMount: options?.retryOnMount,
    };
  });
}

export async function invalidateGithubLinkStatus() {
  const options = githubLinkStatusQueryOptions();
  // The account link is also GitHub's connector.
  await queryClient.invalidateQueries({
    queryKey: connectorKeys.list.queryKey,
  });
  // A pre-OAuth request must not overwrite the newly verified connection.
  await queryClient.cancelQueries({ queryKey: options.queryKey });
  await queryClient.invalidateQueries({
    queryKey: options.queryKey,
    refetchType: 'none',
  });
  // Invalidation skips queries whose observers are all disabled (for example,
  // skipPreviewFetch mentions). Explicit fetching refreshes those readers too.
  // Keep refresh failures in query state, not in the completed OAuth result.
  return queryClient.prefetchQuery({ ...options, staleTime: 0 });
}

/**
 * The viewer's GitHub link status, read fresh, so a decision to send the
 * browser to GitHub does not rest on a stale cache.
 */
export async function readGithubLinkStatus(): Promise<GithubLinkStatus> {
  const link = await queryClient.fetchQuery({
    ...githubLinkStatusQueryOptions(),
    staleTime: 0,
  });
  return link.status;
}

/**
 * The GitHub authorization URL that links the user's account, or relinks one
 * whose token stopped working; the callback returns to `originalUrl`.
 */
export async function githubLinkAuthorizationUrl(originalUrl: string) {
  return await throwOnErr(() => authServiceClient.initGithubLink(originalUrl));
}

export function useInitGithubLinkMutation() {
  return useMutation(() => ({
    mutationFn: async (originalUrl?: string) =>
      await throwOnErr(() => authServiceClient.initGithubLink(originalUrl)),
  }));
}

export function useReauthenticateGithubMutation() {
  return useMutation(() => ({
    mutationFn: async (originalUrl?: string) =>
      await throwOnErr(() =>
        authServiceClient.reauthenticateGithub(originalUrl)
      ),
  }));
}
