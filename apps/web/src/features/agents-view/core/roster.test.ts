import { Model } from '@core/component/AI/constant/model';
import { CURSOR_BOT_ID } from '@core/constant/cursorAgent';
import { COWORK_AGENT_BOT_ID } from '@core/constant/coworkAgent';
import { COWORK_CODER_BOT_ID } from '@core/constant/coworkCoder';
import { COWORK_NEW_BOT_ID } from '@core/constant/coworkNew';
import { describe, expect, it } from 'vitest';
import { agentPickerGroups } from './agent-picker-groups';
import {
  buildAgentRoster,
  kindForBot,
  COWORK_PERSONA_ID,
  type PersistedAgentLike,
  type RosterInput,
  rosterAgentForMention,
  rosterForAgentPicker,
} from './roster';

function persisted(
  overrides: Partial<PersistedAgentLike> & { harness: string }
): PersistedAgentLike {
  return {
    bot: {
      id: `bot-${overrides.harness}`,
      name: 'Agent',
      handle: 'agent',
      owner: { type: 'user', user_id: 'cowork|me@example.com' },
    },
    default_model: 'claude-sonnet-5',
    ...overrides,
  };
}

const EMPTY: RosterInput = {
  agents: [],
  runtimes: [],
  cursorConnected: false,
  cursorNeedsConnection: true,
};

describe('buildAgentRoster', () => {
  it('leads with the first-party agents and coders', () => {
    const roster = buildAgentRoster(EMPTY);
    expect(roster.map((agent) => [agent.id, agent.kind])).toEqual([
      [COWORK_PERSONA_ID, 'agent'],
      [CURSOR_BOT_ID, 'coder'],
    ]);
    expect(roster[0]?.botId).toBeUndefined();
    expect(roster.every((agent) => agent.share === 'system')).toBe(true);
  });

  it('offers to connect Cursor until it is connected', () => {
    const cursor = buildAgentRoster(EMPTY).find((a) => a.id === CURSOR_BOT_ID);
    expect(cursor?.unavailableReason).toBe('Connect Cursor to start it');
    expect(cursor?.connectLabel).toBe('Connect Cursor');
    expect(cursor?.runtime.connected).toBe(false);

    const connected = buildAgentRoster({
      ...EMPTY,
      cursorConnected: true,
      cursorNeedsConnection: false,
      cursorDefaultModel: 'gpt-5',
    }).find((a) => a.id === CURSOR_BOT_ID);
    expect(connected?.unavailableReason).toBeUndefined();
    expect(connected?.connectLabel).toBeUndefined();
    expect(connected?.defaultModel).toBe('gpt-5');
  });

  it('classifies saved agents by harness and reads their runtime', () => {
    const roster = buildAgentRoster({
      ...EMPTY,
      cursorConnected: true,
      runtimes: [{ id: 'h1', name: 'wolf-laptop', connected: false }],
      agents: [
        persisted({ harness: 'in-memory' }),
        persisted({
          harness: 'cursor',
          bot: {
            id: 'bot-cursor',
            name: 'Reviewer',
            handle: 'reviewer',
            owner: { type: 'team', team_id: 't1' },
          },
        }),
        persisted({ harness: 'coworkd', harness_id: 'h1' }),
        persisted({ harness: 'coworkd', harness_id: 'gone' }),
      ],
    });
    const saved = roster.slice(2);
    expect(saved.map((agent) => agent.kind)).toEqual([
      'agent',
      'coder',
      'coder',
      'coder',
    ]);
    expect(saved[0]?.runtime).toEqual({
      label: 'Cowork Agent',
      connected: true,
    });
    expect(saved[0]?.unavailableReason).toBeUndefined();
    expect(saved[1]?.share).toBe('team');
    expect(saved[1]?.runtime).toEqual({ label: 'Cursor', connected: true });
    expect(saved[2]?.runtime).toEqual({
      label: 'wolf-laptop',
      connected: false,
    });
    expect(saved[2]?.unavailableReason).toBe('Its machine is disconnected');
    expect(saved[2]?.connectLabel).toBe('Reconnect machine');
    expect(saved[2]?.offline).toBe(true);
    expect(saved[1]?.offline).toBeFalsy();
    expect(saved[3]?.runtime.label).toBe('Disconnected machine');
  });

  it("starts a Cowork agent saved on a retired model on that model's replacement", () => {
    const roster = buildAgentRoster({
      ...EMPTY,
      agents: [
        persisted({
          harness: 'in-memory',
          default_model: 'anthropic/claude-haiku-4-5',
        }),
        persisted({ harness: 'coworkd', default_model: 'openai/gpt-5.6' }),
      ],
    });
    expect(roster.slice(2).map((agent) => agent.defaultModel)).toEqual([
      Model.haiku55,
      'openai/gpt-5.6',
    ]);
  });

  it('marks an agent on a turned-off Cowork computer powered off, never reconnectable', () => {
    const roster = buildAgentRoster({
      ...EMPTY,
      runtimes: [
        { id: 'h1', name: 'Agent Box', connected: false, computer_id: 'c1' },
      ],
      agents: [persisted({ harness: 'coworkd', harness_id: 'h1' })],
    });
    const agent = roster[2];
    expect(agent?.poweredOff).toBe(true);
    expect(agent?.offline).toBe(false);
    expect(agent?.connectLabel).toBeUndefined();
    expect(agent?.unavailableReason).toBe(
      'Turn its computer on in Settings → Machines'
    );
    expect(
      agentPickerGroups(roster).map((group) => [
        group.label,
        group.agents.map((item) => item.id),
      ])
    ).toEqual([
      ['Your agents', ['bot-coworkd']],
      ['Needs connection', [CURSOR_BOT_ID]],
    ]);
  });

  it('can start a saved agent on a connected coworkd runtime from here', () => {
    const roster = buildAgentRoster({
      ...EMPTY,
      runtimes: [{ id: 'h1', name: 'wolf-laptop', connected: true }],
      agents: [persisted({ harness: 'coworkd', harness_id: 'h1' })],
    });
    expect(roster.at(-1)?.runtime).toEqual({
      label: 'wolf-laptop',
      connected: true,
    });
    expect(roster.at(-1)?.unavailableReason).toBeUndefined();
  });

  it.each(['none', 'read'] as const)(
    'offers access to a coding agent whose runtime the viewer has as %s',
    (access) => {
      const roster = buildAgentRoster({
        ...EMPTY,
        runtimes: [{ id: 'h1', name: 'box', connected: true, access }],
        agents: [persisted({ harness: 'coworkd', harness_id: 'h1' })],
      });
      expect(roster.at(-1)?.needsRuntimeAccess).toBe(true);
      expect(roster.at(-1)?.connectLabel).toBe('Request access');
    }
  );

  it('lets anyone reach a resident, and users start a coding agent', () => {
    const resident = buildAgentRoster({
      ...EMPTY,
      runtimes: [{ id: 'h1', name: 'box', connected: true, access: 'none' }],
      agents: [
        persisted({ harness: 'coworkd', harness_id: 'h1', is_coding: false }),
      ],
    });
    expect(resident.at(-1)?.needsRuntimeAccess).toBe(false);
    // Saved as a chat agent, it is offered in the Chat composer, not Code.
    expect(resident.at(-1)?.kind).toBe('agent');

    const user = buildAgentRoster({
      ...EMPTY,
      runtimes: [{ id: 'h1', name: 'box', connected: true, access: 'user' }],
      agents: [persisted({ harness: 'coworkd', harness_id: 'h1' })],
    });
    expect(user.at(-1)?.needsRuntimeAccess).toBe(false);
    expect(user.at(-1)?.kind).toBe('coder');

    // Only a machine has residents: Cursor runs code whatever was saved.
    const cursor = buildAgentRoster({
      ...EMPTY,
      agents: [persisted({ harness: 'cursor', is_coding: false })],
    });
    expect(cursor.at(-1)?.kind).toBe('coder');
  });
});

describe('rosterForAgentPicker and kindForBot', () => {
  const roster = buildAgentRoster({
    ...EMPTY,
    agents: [
      persisted({ harness: 'in-memory' }),
      persisted({ harness: 'cursor' }),
      persisted({ harness: 'coworkd' }),
      persisted({ harness: 'sandbox' }),
      persisted({ harness: 'codex-cloud' }),
      persisted({ harness: 'future-runtime' }),
      persisted({
        harness: 'in-memory',
        bot: { id: COWORK_AGENT_BOT_ID, name: 'Cowork', handle: 'cowork' },
      }),
      persisted({
        harness: 'in-memory',
        bot: {
          id: `bot|${COWORK_AGENT_BOT_ID}`,
          name: 'Cowork',
          handle: 'cowork',
        },
      }),
      persisted({
        harness: 'in-memory',
        bot: { id: 'saved-cowork-name', name: 'Cowork', handle: 'my-cowork' },
      }),
    ],
  });

  it('includes every runtime and excludes only the built-in Cowork identity', () => {
    expect(rosterForAgentPicker(roster).map((a) => a.id)).toEqual([
      CURSOR_BOT_ID,
      'bot-in-memory',
      'bot-cursor',
      'bot-coworkd',
      'bot-sandbox',
      'bot-codex-cloud',
      'bot-future-runtime',
      'saved-cowork-name',
    ]);
  });

  it.each(['codex-cloud', 'future-runtime'])(
    'does not block an agent just because its runtime is %s',
    (harness) => {
      const agent = roster.find((entry) => entry.harness === harness);
      expect(agent?.unavailableReason).toBeUndefined();
      expect(agent?.runtime.connected).toBe(true);
    }
  );

  it('resolves a session bot to its kind, defaulting to Chat', () => {
    expect(kindForBot('bot-cursor', roster)).toBe('coder');
    expect(kindForBot(`bot|${COWORK_CODER_BOT_ID}`, roster)).toBe('coder');
    expect(kindForBot('bot-in-memory', roster)).toBe('agent');
    expect(kindForBot('someone-elses-bot', roster)).toBe('agent');
    expect(kindForBot(undefined, roster)).toBe('agent');
  });
});

describe('rosterAgentForMention', () => {
  const roster = buildAgentRoster({
    ...EMPTY,
    agents: [persisted({ harness: 'coworkd' })],
  });

  it('finds the agent a bot mention names, and Cowork as the default persona', () => {
    expect(rosterAgentForMention(roster, `bot|${CURSOR_BOT_ID}`)?.id).toBe(
      CURSOR_BOT_ID
    );
    expect(rosterAgentForMention(roster, 'bot|bot-coworkd')?.botId).toBe(
      'bot-coworkd'
    );
    expect(rosterAgentForMention(roster, `bot|${COWORK_AGENT_BOT_ID}`)?.id).toBe(
      COWORK_PERSONA_ID
    );
    // The @ menu's Cowork is the agent-session bot.
    expect(rosterAgentForMention(roster, `bot|${COWORK_NEW_BOT_ID}`)?.id).toBe(
      COWORK_PERSONA_ID
    );
  });

  it('ignores people and bots outside the roster', () => {
    expect(
      rosterAgentForMention(roster, 'cowork|me@example.com')
    ).toBeUndefined();
    expect(rosterAgentForMention(roster, 'bot|unknown')).toBeUndefined();
  });
});
