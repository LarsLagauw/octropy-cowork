import type { IUser } from '@core/user/types';
import type { Accessor } from 'solid-js';

/**
 * Built-in agent entries shared by every message composer. Account setup does
 * not hide a mention: the harness answers with a connection prompt in the
 * thread when setup is needed, so replies link to Settings → Harness rather
 * than the entry disappearing. The built-in Cursor and Codex entries
 * follow their rollout flags. Mentions are re-tagged as bot mentions at send
 * time.
 *
 * Cowork gets exactly one entry. Both Cowork bots are dropped from the incoming
 * list first, so a stray participant or channel-bot row cannot put a second
 * "Cowork" in the menu; the rollout then decides which id that one entry
 * carries.
 */
export function useAgentMentionUsers(
  users: Accessor<IUser[]>,
  enabled: Accessor<boolean> = () => true
): Accessor<IUser[]> {
  const transform = useAgentMentionUserTransform(enabled);
  return () => transform(users());
}

/** People only: this app has no agents to mention. */
export function useAgentMentionUserTransform(
  _enabled: Accessor<boolean> = () => true
): (users: readonly IUser[]) => IUser[] {
  return (users) => users.filter((user) => !user.id.startsWith('bot|'));
}
