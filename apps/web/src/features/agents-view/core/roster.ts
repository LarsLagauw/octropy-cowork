import { currentModelId } from '@core/component/AI/constant/model';
import {
  CURSOR_BOT_HANDLE,
  CURSOR_BOT_ID,
  CURSOR_BOT_NAME,
} from '@core/constant/cursorAgent';
import {
  isCoworkAgentId,
  COWORK_AGENT_HANDLE,
  COWORK_AGENT_NAME,
  COWORK_HARNESS_NAME,
} from '@core/constant/coworkAgent';
import { isCoworkNewId } from '@core/constant/coworkNew';
import {
  type AgentKind,
  isCoworkHarness,
  kindForAgent,
  systemBotKind,
} from './agent-kind';

/**
 * Cowork's own chat agent: the deployment's managed default. Started without a
 * `botId`, so the server picks the runtime it is configured to run it on.
 */
export const COWORK_PERSONA_ID = 'cowork';

/** The fields of a persisted agent the roster reads. Structural, so the wire
 *  type satisfies it without the core importing the client. */
export type PersistedAgentLike = {
  bot: {
    id: string;
    name: string;
    handle: string;
    description?: string | null;
    avatar_url?: string | null;
    created_by?: string | null;
    owner?:
      | { type: 'user'; user_id: string }
      | { type: 'team'; team_id: string }
      | null;
  };
  harness: string;
  harness_id?: string | null;
  /** Coding agents run the prompter's instructions; others live on the machine. */
  is_coding?: boolean;
  default_model: string;
};

/** A registered coworkd runtime, as far as the roster cares. */
export type RuntimeLike = {
  id: string;
  name: string;
  connected: boolean;
  access?: 'owner' | 'user' | 'read' | 'none';
  /** Set for a team's Cowork computer, which is powered off when away. */
  computer_id?: string | null;
};

type RosterShare = 'system' | 'team' | 'private';

/** One agent or coder as the composer, carousel, and roster page show it. */
export type RosterAgent = {
  /** Persona id: the bot id, or `COWORK_PERSONA_ID` for Cowork's default. */
  id: string;
  /** Bot to start sessions for; absent for Cowork's default persona. */
  botId?: string;
  kind: AgentKind;
  name: string;
  handle: string;
  description?: string;
  avatarUrl?: string;
  harness: string;
  harnessId?: string;
  defaultModel?: string;
  share: RosterShare;
  /** Where it runs, as a person would say it, and whether that is reachable. */
  runtime: { label: string; connected: boolean };
  ownerId?: string;
  /** Why it cannot be started from the composer right now, when it cannot. */
  unavailableReason?: string;
  /**
   * Its paired machine is not connected. Distinct from an unconfigured
   * built-in runtime: there is nothing to set up, the computer is just away,
   * so surfaces mark it "Offline" rather than offering a connect flow.
   */
  offline?: boolean;
  /** Its Cowork computer is turned off; it starts again from the ⋯ menu. */
  poweredOff?: boolean;
  /** An unavailable agent with a setup action stays clickable. */
  connectLabel?: string;
  /** The viewer must be given access to its runtime before prompting it. */
  needsRuntimeAccess?: boolean;
  /** The persisted record behind a user-made agent; absent for system ones. */
  persisted?: PersistedAgentLike;
};

export type RosterInput = {
  agents: readonly PersistedAgentLike[];
  runtimes: readonly RuntimeLike[];
  cursorConnected: boolean;
  /** Cursor's status is known and it is not connected, so offer to connect. */
  cursorNeedsConnection: boolean;
  coworkDefaultModel?: string;
  cursorDefaultModel?: string;
};

/** The product name of a runtime, from the harness slug bots are stored with. */
export function runtimeLabel(
  harness: string,
  harnessId: string | undefined,
  runtimes: readonly RuntimeLike[]
): string {
  switch (harness) {
    case 'in-memory':
    case 'cowork-inmem':
      return COWORK_HARNESS_NAME;
    case 'cursor':
      return 'Cursor';
    case 'coworkd':
      return (
        runtimes.find((runtime) => runtime.id === harnessId)?.name ??
        'Disconnected machine'
      );
    default:
      return harness;
  }
}

function runtimeConnected(
  harness: string,
  harnessId: string | undefined,
  input: Pick<RosterInput, 'runtimes' | 'cursorConnected'>
): boolean {
  switch (harness) {
    case 'in-memory':
    case 'cowork-inmem':
      return true;
    case 'cursor':
      return input.cursorConnected;
    case 'coworkd':
      return (
        input.runtimes.find((runtime) => runtime.id === harnessId)?.connected ??
        false
      );
    default:
      // Cloud runtimes have no paired-machine connection; the service owns
      // their availability and reports setup errors when they are used.
      return true;
  }
}

/** Why a saved agent can't start from the composer, and what fixes it. */
function availability(
  agent: PersistedAgentLike,
  input: RosterInput,
  state: {
    connected: boolean;
    poweredOff: boolean;
    disconnected: boolean;
    needsRuntimeAccess: boolean;
  }
): Pick<RosterAgent, 'connectLabel' | 'unavailableReason'> {
  if (agent.harness === 'cursor' && input.cursorNeedsConnection)
    return {
      connectLabel: 'Connect Cursor',
      unavailableReason: state.connected
        ? undefined
        : 'Connect Cursor to start it',
    };
  if (state.needsRuntimeAccess)
    return {
      connectLabel: 'Request access',
      unavailableReason: 'You need access to its machine',
    };
  if (state.poweredOff)
    return {
      unavailableReason: 'Turn its computer on in Settings → Machines',
    };
  if (state.disconnected)
    return {
      connectLabel: 'Reconnect machine',
      unavailableReason: 'Its machine is disconnected',
    };
  if (agent.harness === 'cursor' && !state.connected)
    return { unavailableReason: 'Connect Cursor to start it' };
  return {};
}

function persistedAgent(
  agent: PersistedAgentLike,
  input: RosterInput
): RosterAgent {
  const harnessId = agent.harness_id ?? undefined;
  const connected = runtimeConnected(agent.harness, harnessId, input);
  const runtime = input.runtimes.find((item) => item.id === harnessId);
  // A computer that is away is turned off; there is nothing to reconnect.
  const poweredOff =
    agent.harness === 'coworkd' && !connected && !!runtime?.computer_id;
  const disconnected = agent.harness === 'coworkd' && !connected && !poweredOff;
  // A resident answers anyone who can reach it; a coding agent needs the person
  // prompting it to have access to its machine.
  const runtimeAccess = runtime?.access;
  const needsRuntimeAccess =
    agent.is_coding !== false &&
    (runtimeAccess === 'none' || runtimeAccess === 'read');
  return {
    id: agent.bot.id,
    botId: agent.bot.id,
    kind: kindForAgent(agent.harness, agent.is_coding),
    name: agent.bot.name,
    handle: agent.bot.handle,
    description: agent.bot.description ?? undefined,
    avatarUrl: agent.bot.avatar_url ?? undefined,
    harness: agent.harness,
    harnessId,
    // A Cowork agent saved on a retired model runs on its replacement.
    defaultModel: isCoworkHarness(agent.harness)
      ? currentModelId(agent.default_model)
      : agent.default_model,
    share: agent.bot.owner?.type === 'team' ? 'team' : 'private',
    runtime: {
      label: runtimeLabel(agent.harness, harnessId, input.runtimes),
      connected,
    },
    ownerId:
      agent.bot.owner?.type === 'user'
        ? agent.bot.owner.user_id
        : (agent.bot.created_by ?? undefined),
    offline: disconnected,
    poweredOff,
    needsRuntimeAccess,
    ...availability(agent, input, {
      connected,
      poweredOff,
      disconnected,
      needsRuntimeAccess,
    }),
    persisted: agent,
  };
}

/**
 * Everyone the composer can pick from: the first-party agents lead, then the
 * saved ones the caller can start (their own, team-shared, and the ones they
 * can `@` mention).
 */
export function buildAgentRoster(input: RosterInput): RosterAgent[] {
  return [
    {
      id: COWORK_PERSONA_ID,
      kind: 'agent',
      name: COWORK_AGENT_NAME,
      handle: COWORK_AGENT_HANDLE,
      harness: 'in-memory',
      defaultModel: input.coworkDefaultModel,
      share: 'system',
      runtime: { label: COWORK_HARNESS_NAME, connected: true },
    },
    {
      id: CURSOR_BOT_ID,
      botId: CURSOR_BOT_ID,
      kind: 'coder',
      name: CURSOR_BOT_NAME,
      handle: CURSOR_BOT_HANDLE,
      description: 'Cursor cloud agents, run with your Cursor account.',
      harness: 'cursor',
      defaultModel: input.cursorDefaultModel,
      share: 'system',
      runtime: { label: 'Cursor', connected: input.cursorConnected },
      unavailableReason: input.cursorConnected
        ? undefined
        : 'Connect Cursor to start it',
      connectLabel: input.cursorNeedsConnection ? 'Connect Cursor' : undefined,
    },
    ...input.agents.map((agent) => persistedAgent(agent, input)),
  ];
}

/** Every agent belongs in the picker; Cowork is represented by model choices. */
export function rosterForAgentPicker(
  roster: readonly RosterAgent[]
): RosterAgent[] {
  return roster.filter(
    (agent) =>
      agent.id !== COWORK_PERSONA_ID && !isCoworkAgentId(agent.botId ?? agent.id)
  );
}

/**
 * The kind of a bot the caller can see: fixed for first-party bots, the
 * roster's for saved agents, and unknown for anything else.
 */
export function knownKindForBot(
  botId: string | null | undefined,
  roster: readonly RosterAgent[]
): AgentKind | undefined {
  if (!botId) return undefined;
  const bare = botId.startsWith('bot|') ? botId.slice('bot|'.length) : botId;
  return (
    systemBotKind(bare) ?? roster.find((agent) => agent.botId === bare)?.kind
  );
}

/**
 * The kind of the bot behind a session, and Chat for anything the roster
 * cannot see (a teammate's private agent, or one since deleted).
 */
export function kindForBot(
  botId: string | null | undefined,
  roster: readonly RosterAgent[]
): AgentKind {
  return knownKindForBot(botId, roster) ?? 'agent';
}

/**
 * The roster agent a mention names: mentions carry the `bot|<uuid>` principal,
 * and Cowork's mention stands for the default persona, which has no bot id.
 */
export function rosterAgentForMention(
  roster: readonly RosterAgent[],
  mentionedId: string
): RosterAgent | undefined {
  if (!mentionedId.startsWith('bot|')) return undefined;
  // The @ menu mentions Cowork as the agent-session bot (`coworkMentionUser`);
  // older content uses the classic chat bot. Both are Cowork's persona.
  if (isCoworkNewId(mentionedId) || isCoworkAgentId(mentionedId)) {
    return roster.find((agent) => agent.id === COWORK_PERSONA_ID);
  }
  const botId = mentionedId.slice('bot|'.length);
  return roster.find((agent) => agent.botId === botId);
}
