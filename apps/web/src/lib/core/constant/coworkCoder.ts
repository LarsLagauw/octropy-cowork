/**
 * Identity for the first-party "Cowork Coding Agent" system bot. Mirrors
 * `bot_id::COWORK_CODER_BOT_ID` on the backend. Deliberately a distinct bot
 * from Cowork (see `coworkAgent.ts`): mentioning Cowork answers in chat, while
 * mentioning Cowork Coding Agent opens a sandboxed coding-agent session.
 */
export const COWORK_CODER_BOT_ID = '00000000-0000-0000-0000-00000000a9e7';

/**
 * Canonical principal id for Cowork Coding Agent, matching the `bot|<uuid>` form used
 * for bot senders and participants everywhere else.
 */
export const COWORK_CODER_PRINCIPAL_ID = `bot|${COWORK_CODER_BOT_ID}`;

/** Display name for Cowork Coding Agent. */
export const COWORK_CODER_NAME = 'Cowork Coding Agent';

/** Handle used to find Cowork Coding Agent in the mention typeahead (`@coder`). */
export const COWORK_CODER_HANDLE = 'coder';

/**
 * Whether an id refers to the Cowork Coding Agent bot. Accepts both the bare UUID and
 * the `bot|<uuid>` participant/sender form.
 */
export function isCoworkCoderId(id: string | undefined): boolean {
  if (!id) return false;
  const bare = id.startsWith('bot|') ? id.slice('bot|'.length) : id;
  return bare === COWORK_CODER_BOT_ID;
}
