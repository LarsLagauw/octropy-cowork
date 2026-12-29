/**
 * Identity for the agent-session half of Cowork. Mirrors
 * `bot_id::COWORK_NEW_BOT_ID` on the backend. A distinct bot from the classic
 * chat reply (see `coworkAgent.ts`) because one id cannot mean both, but not a
 * distinct persona: both are "Cowork", and a `@cowork` mention targets this one.
 */
export const COWORK_NEW_BOT_ID = '00000000-0000-0000-0000-00000000a2a2';

/**
 * Canonical principal id for the agent-session Cowork bot, matching the
 * `bot|<uuid>` form used for bot senders and participants everywhere else.
 */
export const COWORK_NEW_PRINCIPAL_ID = `bot|${COWORK_NEW_BOT_ID}`;

/**
 * Whether an id refers to the agent-session Cowork bot. Accepts both the bare
 * UUID and the `bot|<uuid>` participant/sender form.
 */
export function isCoworkNewId(id: string | undefined): boolean {
  if (!id) return false;
  const bare = id.startsWith('bot|') ? id.slice('bot|'.length) : id;
  return bare === COWORK_NEW_BOT_ID;
}
