import { TeamRole } from '@service-auth/generated/schemas/teamRole';
import { cleanup, render } from '@solidjs/testing-library';
import { QueryClient, QueryClientProvider } from '@tanstack/solid-query';
import { afterEach, expect, it, vi } from 'vitest';
import { teamKeys } from './keys';
import { useIsAdminOfTeammate } from './teams';

let viewerId = 'cowork|admin@example.com';

vi.mock('@service-auth/client', () => ({ authServiceClient: {} }));
vi.mock('@core/context/user', () => ({
  useIsAuthenticated: () => () => true,
  useUserId: () => () => viewerId,
}));

afterEach(() => {
  cleanup();
  viewerId = 'cowork|admin@example.com';
});

function renderCheck(client: QueryClient) {
  let check: ((memberUserId: string) => boolean) | undefined;
  function Harness() {
    check = useIsAdminOfTeammate();
    return null;
  }
  render(() => (
    <QueryClientProvider client={client}>
      <Harness />
    </QueryClientProvider>
  ));
  return (memberUserId: string) => check!(memberUserId);
}

it('only matches members of a team the viewer administers', () => {
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Number.POSITIVE_INFINITY } },
  });
  client.setQueryData(teamKeys.currentTeam.queryKey, {
    team: { id: 'team-a' },
    members: [
      { user_id: 'cowork|admin@example.com', role: TeamRole.admin },
      { user_id: 'cowork|Teammate@Example.com', role: TeamRole.member },
      { user_id: 'cowork|member@example.com', role: TeamRole.member },
    ],
  });

  const check = renderCheck(client);
  expect(check('cowork|teammate@example.com')).toBe(true);
  expect(check('cowork|outsider@example.com')).toBe(false);
  expect(check('')).toBe(false);

  viewerId = 'cowork|member@example.com';
  expect(check('cowork|teammate@example.com')).toBe(false);
  client.clear();
});
