/**
 * Identity for the first-party "Cowork" system bot. Mirrors
 * `bot_id::COWORK_AI_BOT_ID` on the backend. Cowork is a global system bot
 * available in every channel; mentioning it triggers an AI reply in a thread.
 */
export const COWORK_AGENT_BOT_ID = '00000000-0000-0000-0000-00000000a1a1';

/**
 * Canonical principal id for Cowork, matching the `bot|<uuid>` form used for
 * bot senders and participants everywhere else. New mentions must always use
 * this form; the bare UUID is only accepted for historical content.
 */
export const COWORK_AGENT_PRINCIPAL_ID = `bot|${COWORK_AGENT_BOT_ID}`;

/** Display name for Cowork. */
export const COWORK_AGENT_NAME = 'Cowork';

/**
 * User-facing name for Cowork's built-in harness (`in-memory` / `cowork-inmem`).
 * Wire slugs stay as they are; this is only what the UI prints.
 */
export const COWORK_HARNESS_NAME = 'Cowork Agent';

/** Handle used to find Cowork in the mention typeahead (`@cowork`). */
export const COWORK_AGENT_HANDLE = 'cowork';

/**
 * Whether an id refers to the Cowork bot. Accepts both the bare UUID and
 * the `bot|<uuid>` participant/sender form.
 */
export function isCoworkAgentId(id: string | undefined): boolean {
  if (!id) return false;
  const bare = id.startsWith('bot|') ? id.slice('bot|'.length) : id;
  return bare === COWORK_AGENT_BOT_ID;
}

/**
 * Whether an id is a bot principal: the canonical `bot|<uuid>` form used for
 * bot senders, participants, and mentions, or the Cowork bot's bare UUID
 * (accepted for historical content only).
 */
export function isBotPrincipalId(id: string | undefined): boolean {
  return id?.startsWith('bot|') === true || isCoworkAgentId(id);
}
