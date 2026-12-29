import { throwOnErr } from '@core/util/result';
import { authServiceClient } from '@service-auth/client';
import type { UserName } from '@service-auth/generated/schemas/userName';
import { queryOptions, useQuery } from '@tanstack/solid-query';
import type { Accessor } from 'solid-js';
import { authKeys } from './keys';

/** A person's Cowork account, found by their exact user ID. */
export type CoworkAccount = { id: string; name: string };

const ACCOUNT_STALE_MS = 60_000;

function accountName(user: UserName): string {
  return [user.first_name, user.last_name]
    .filter((part) => part && part !== 'N/A')
    .join(' ');
}

function coworkAccountQueryOptions(userId: string) {
  return queryOptions({
    queryKey: authKeys.coworkAccount(userId).queryKey,
    queryFn: async (): Promise<CoworkAccount | null> => {
      const { names } = await throwOnErr(() =>
        authServiceClient.getUserNames({ user_ids: [userId] })
      );
      // Names come back only for people with an account; agents have no
      // address anyone would type.
      const account = names.find(
        (user) => user.id.toLowerCase() === userId && !user.is_agent
      );
      return account ? { id: userId, name: accountName(account) } : null;
    },
    staleTime: ACCOUNT_STALE_MS,
  });
}

/**
 * The Cowork account a lowercase user ID belongs to, `null` when nobody has
 * one; disabled while `userId` is undefined.
 */
export function useCoworkAccountQuery(userId: Accessor<string | undefined>) {
  return useQuery(() => ({
    ...coworkAccountQueryOptions(userId() ?? ''),
    enabled: userId() !== undefined,
  }));
}
