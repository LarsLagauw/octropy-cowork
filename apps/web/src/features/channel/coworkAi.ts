import {
  CODEX_BOT_NAME,
  CODEX_BOT_PRINCIPAL_ID,
} from '@core/constant/codexAgent';
import {
  CURSOR_BOT_NAME,
  CURSOR_BOT_PRINCIPAL_ID,
} from '@core/constant/cursorAgent';
import { COWORK_AGENT_NAME } from '@core/constant/coworkAgent';
import { COWORK_NEW_PRINCIPAL_ID } from '@core/constant/coworkNew';
import type { IUser } from '@core/user/types';

// Re-export the shared Cowork identity under the names used in this package.
export {
  isCoworkAgentId as isCoworkAiId,
  COWORK_AGENT_BOT_ID as COWORK_AI_BOT_ID,
  COWORK_AGENT_HANDLE as COWORK_AI_HANDLE,
  COWORK_AGENT_NAME as COWORK_AI_NAME,
  COWORK_AGENT_PRINCIPAL_ID as COWORK_AI_PRINCIPAL_ID,
} from '@core/constant/coworkAgent';
export { isCoworkCoderId } from '@core/constant/coworkCoder';
export { isCoworkNewId } from '@core/constant/coworkNew';

/**
 * The single synthetic [`IUser`] entry for Cowork in the channel `@`-mention
 * typeahead. The mention rides the existing user-mention machinery and is
 * re-tagged as a bot mention at send time (see `authoredMentions`). `email` is set
 * to the display name so the typeahead shows just "Cowork". The id uses the
 * canonical `bot|<uuid>` principal form so persisted mention content matches
 * bot sender/participant ids.
 *
 * `@cowork` opens an agent session.
 */
export function coworkMentionUser(): IUser {
  return {
    id: COWORK_NEW_PRINCIPAL_ID,
    name: COWORK_AGENT_NAME,
    email: COWORK_AGENT_NAME,
  };
}

/**
 * The Cursor bot as a synthetic mention user, exactly like
 * [`coworkMentionUser`]. Mentioning it opens an agent session served by
 * a Cursor cloud agent.
 */
export function cursorMentionUser(): IUser {
  return {
    id: CURSOR_BOT_PRINCIPAL_ID,
    name: CURSOR_BOT_NAME,
    email: CURSOR_BOT_NAME,
  };
}

/** Codex as a bot mention, using the canonical principal identifier. */
export function codexMentionUser(): IUser {
  return {
    id: CODEX_BOT_PRINCIPAL_ID,
    name: CODEX_BOT_NAME,
    email: CODEX_BOT_NAME,
  };
}
