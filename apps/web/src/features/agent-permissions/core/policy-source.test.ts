import { describe, expect, it } from 'vitest';
import {
  type CoworkIds,
  newAgentPolicyCall,
  policyAgentId,
  policySource,
  sameAgent,
} from './policy-source';

const COWORK: CoworkIds = { persona: 'cowork-persona', agent: 'cowork-agent' };

describe('policyAgentId', () => {
  it("keys Cowork's persona row by the Cowork bot and leaves others alone", () => {
    expect(policyAgentId('cowork-persona', COWORK)).toBe('cowork-agent');
    expect(policyAgentId('bot-1', COWORK)).toBe('bot-1');
    expect(sameAgent('cowork-persona', 'cowork-agent', COWORK)).toBe(true);
    expect(sameAgent('bot-1', 'cowork-agent', COWORK)).toBe(false);
  });
});

describe('policySource', () => {
  it('follows the agent the server says it follows', () => {
    expect(
      policySource({
        followsAgentId: 'cowork-agent',
        sharedWith: ['cowork-agent'],
      })
    ).toEqual({ mode: 'follow', agentId: 'cowork-agent' });
  });

  it('is its own policy otherwise, naming who shares it', () => {
    expect(policySource({ sharedWith: ['bot-2'] })).toEqual({
      mode: 'own',
      sharedWith: ['bot-2'],
    });
    expect(policySource({ sharedWith: [] })).toEqual({
      mode: 'own',
      sharedWith: [],
    });
  });
});

describe('newAgentPolicyCall', () => {
  it('follows the chosen agent by its policy id', () => {
    expect(
      newAgentPolicyCall(
        'new-bot',
        { mode: 'follow', agentId: 'cowork-persona' },
        COWORK
      )
    ).toEqual({
      type: 'follow',
      agentId: 'new-bot',
      followAgentId: 'cowork-agent',
    });
  });

  it('fills its own policy with the draft', () => {
    const entries = [
      { target: { kind: 'delete' as const }, state: 'deny' as const },
    ];
    expect(
      newAgentPolicyCall('new-bot', { mode: 'own', entries }, COWORK)
    ).toEqual({ type: 'set-entries', agentId: 'new-bot', set: entries });
  });

  it('needs no call for an empty own draft', () => {
    expect(
      newAgentPolicyCall('new-bot', { mode: 'own', entries: [] }, COWORK)
    ).toBeUndefined();
  });
});
