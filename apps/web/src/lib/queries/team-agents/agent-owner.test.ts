import { createRoot } from 'solid-js';
import { beforeEach, describe, expect, it, vi } from 'vitest';

const state = vi.hoisted(() => ({
  enabledCalls: [] as boolean[],
  /** The agents' first read is still out. */
  agentsPending: false,
  team: {
    isSuccess: true,
    isPending: false,
    data: {
      team: { id: 'team-1', owner_id: 'cowork|owner@example.com' },
      members: [
        { user_id: 'cowork|owner@example.com' },
        { user_id: 'cowork|maker@example.com' },
      ],
    },
  },
  agents: {
    isSuccess: true,
    isPending: false,
    data: {
      agents: [
        {
          userId: 'cowork|made@example.com',
          createdBy: 'cowork|maker@example.com',
        },
        { userId: 'cowork|orphan@example.com', createdBy: null },
        {
          userId: 'cowork|left@example.com',
          createdBy: 'cowork|gone@example.com',
        },
      ],
    },
  },
}));

vi.mock('@app/lib/analytics/posthog', () => ({
  useFeatureFlag: () => () => ({ loading: false, enabled: true }),
}));
vi.mock('@core/user', () => ({
  tryCoworkId: (id: string) => id,
  isAgentAccount: (id: string) => id.startsWith('cowork|'),
}));
vi.mock('../team/teams', () => ({
  useCurrentTeamQuery: (enabled: () => boolean) => {
    state.enabledCalls.push(enabled());
    return state.team;
  },
}));
vi.mock('./team-agents', () => ({
  useTeamAgentsQuery: () =>
    state.agentsPending ? { isPending: true, data: undefined } : state.agents,
}));

const { resolveAgentOwnerId, useAgentOwner, useAgentOwnerId } = await import(
  './agent-owner'
);

function ownerOf(userId: string | undefined) {
  return createRoot((dispose) => {
    const owner = useAgentOwnerId(() => userId)();
    dispose();
    return owner;
  });
}

describe('useAgentOwnerId', () => {
  beforeEach(() => {
    state.enabledCalls = [];
  });

  it('names the person who created the agent', () => {
    expect(ownerOf('cowork|made@example.com')).toBe('cowork|maker@example.com');
  });

  it('falls back to the team owner when the creator is unknown', () => {
    expect(ownerOf('cowork|orphan@example.com')).toBe('cowork|owner@example.com');
  });

  it('falls back to the team owner when the creator has left the team', () => {
    expect(ownerOf('cowork|left@example.com')).toBe('cowork|owner@example.com');
  });

  it('is undefined for an account that is not one of the team’s agents', () => {
    expect(ownerOf('cowork|person@example.com')).toBeUndefined();
  });

  it('reads nothing for a bot', () => {
    expect(ownerOf('bot|123')).toBeUndefined();
    expect(state.enabledCalls).toEqual([false]);
  });
});

describe('useAgentOwner', () => {
  function readOf(userId: string) {
    return createRoot((dispose) => {
      const owner = useAgentOwner(() => userId);
      const read = { ownerId: owner.ownerId(), loading: owner.loading() };
      dispose();
      return read;
    });
  }

  it('says it is still loading while the team’s agents are read, rather than naming no owner', () => {
    state.agentsPending = true;
    const read = readOf('cowork|made@example.com');
    state.agentsPending = false;
    expect(read).toEqual({ ownerId: undefined, loading: true });
  });

  it('has finished loading once the agents are read', () => {
    expect(readOf('cowork|made@example.com')).toEqual({
      ownerId: 'cowork|maker@example.com',
      loading: false,
    });
  });
});

describe('resolveAgentOwnerId', () => {
  const team = {
    ownerId: 'cowork|owner@example.com',
    memberIds: new Set(['cowork|owner@example.com', 'cowork|maker@example.com']),
  };

  it('returns the creator while they are on the team and falls back to the team owner otherwise', () => {
    expect(
      resolveAgentOwnerId({ createdBy: 'cowork|maker@example.com' }, team)
    ).toBe('cowork|maker@example.com');
    expect(resolveAgentOwnerId({ createdBy: null }, team)).toBe(
      'cowork|owner@example.com'
    );
    expect(
      resolveAgentOwnerId({ createdBy: 'cowork|gone@example.com' }, team)
    ).toBe('cowork|owner@example.com');
    expect(
      resolveAgentOwnerId({ createdBy: 'cowork|maker@example.com' }, undefined)
    ).toBeUndefined();
  });
});
