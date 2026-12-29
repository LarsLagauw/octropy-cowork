import { CODEX_BOT_PRINCIPAL_ID } from '@core/constant/codexAgent';
import {
  COWORK_AGENT_NAME,
  COWORK_AGENT_PRINCIPAL_ID,
} from '@core/constant/coworkAgent';
import {
  COWORK_CODER_BOT_ID,
  COWORK_CODER_NAME,
  COWORK_CODER_PRINCIPAL_ID,
} from '@core/constant/coworkCoder';
import { COWORK_NEW_PRINCIPAL_ID } from '@core/constant/coworkNew';
import type { IUser } from '@core/user/types';
import { createRoot, createSignal } from 'solid-js';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { codexMentionUser } from './coworkAi';
import { useAgentMentionUsers } from './use-agent-mention-users';

const flags = vi.hoisted(() => ({
  codex: (): boolean => false,
  cursor: (): boolean => false,
}));
vi.mock('@core/constant/featureFlags', () => ({
  enableCodexAgents: { key: 'enable-codex-agents' },
  enableCursorAgents: { key: 'enable-cursor-agents' },
}));
vi.mock('@app/lib/analytics/posthog', () => ({
  useFeatureFlag: (flag: { key: string }) => () => ({
    enabled:
      flag.key === 'enable-codex-agents' ? flags.codex() : flags.cursor(),
  }),
}));

function coworkEntries(users: IUser[]): IUser[] {
  return users.filter((user) => user.name === COWORK_AGENT_NAME);
}

describe('useAgentMentionUsers', () => {
  beforeEach(() => {
    flags.codex = () => false;
    flags.cursor = () => false;
  });

  it('offers Codex only within the Codex rollout, even when it is a participant', () => {
    createRoot((dispose) => {
      const [codex, setCodex] = createSignal(false);
      flags.codex = codex;
      const users = useAgentMentionUsers(() => [codexMentionUser()]);
      const codexIds = () =>
        users()
          .map((user) => user.id)
          .filter((id) => id === CODEX_BOT_PRINCIPAL_ID);
      expect(codexIds()).toEqual([]);
      setCodex(true);
      expect(codexIds()).toEqual([CODEX_BOT_PRINCIPAL_ID]);
      dispose();
    });
  });

  it('offers the agent bot as the only Cowork entry', () => {
    createRoot((dispose) => {
      const users = useAgentMentionUsers(() => []);
      expect(coworkEntries(users())).toEqual([
        {
          id: COWORK_NEW_PRINCIPAL_ID,
          name: COWORK_AGENT_NAME,
          email: COWORK_AGENT_NAME,
        },
      ]);
      dispose();
    });
  });

  it('keeps one Cowork entry when the other Cowork bot is already in the list', () => {
    createRoot((dispose) => {
      const users = useAgentMentionUsers(() => [
        {
          id: COWORK_AGENT_PRINCIPAL_ID,
          name: 'Cowork',
          email: 'Cowork',
        },
        {
          id: COWORK_NEW_PRINCIPAL_ID,
          name: 'cowork(new)',
          email: 'cowork(new)',
        },
      ]);
      expect(coworkEntries(users()).map((user) => user.id)).toEqual([
        COWORK_NEW_PRINCIPAL_ID,
      ]);
      dispose();
    });
  });

  it('excludes the retired coder', () => {
    createRoot((dispose) => {
      const users = useAgentMentionUsers(() => []);
      expect(users().map((user) => user.id)).not.toContain(
        COWORK_CODER_PRINCIPAL_ID
      );

      const person = {
        id: 'person',
        name: 'Person',
        email: 'person@example.com',
      };
      const [enabled, setEnabled] = createSignal(true);
      const participants = [
        person,
        ...[COWORK_CODER_BOT_ID, COWORK_CODER_PRINCIPAL_ID].map((id) => ({
          id,
          name: COWORK_CODER_NAME,
          email: COWORK_CODER_NAME,
        })),
      ];
      const mentions = useAgentMentionUsers(() => participants, enabled);
      expect(mentions()).toContainEqual(person);
      expect(mentions().map((user) => user.id)).not.toContain(
        COWORK_CODER_BOT_ID
      );
      expect(mentions().map((user) => user.id)).not.toContain(
        COWORK_CODER_PRINCIPAL_ID
      );
      setEnabled(false);
      expect(mentions()).toEqual([person]);
      expect(participants).toHaveLength(3);
      dispose();
    });
  });
});
