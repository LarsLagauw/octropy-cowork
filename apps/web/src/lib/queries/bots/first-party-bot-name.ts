import { CODEX_BOT_NAME, isCodexBotId } from '@core/constant/codexAgent';
import { CURSOR_BOT_NAME, isCursorBotId } from '@core/constant/cursorAgent';
import { isCoworkAgentId, COWORK_AGENT_NAME } from '@core/constant/coworkAgent';
import { isCoworkCoderId, COWORK_CODER_NAME } from '@core/constant/coworkCoder';
import { isCoworkNewId } from '@core/constant/coworkNew';
import { isCoworkSystemId, COWORK_SYSTEM_NAME } from '@core/constant/coworkSystem';

/**
 * Display name for a first-party bot (bare UUID or `bot|<uuid>`), resolved
 * from constants so it never waits on the bots list. Undefined for team bots.
 */
export function firstPartyBotName(id: string): string | undefined {
  // Both Cowork bots present as "Cowork": the chat reply and the agent session
  // are the same persona to a reader, only a different id on the wire.
  if (isCoworkAgentId(id) || isCoworkNewId(id)) return COWORK_AGENT_NAME;
  if (isCoworkCoderId(id)) return COWORK_CODER_NAME;
  if (isCodexBotId(id)) return CODEX_BOT_NAME;
  if (isCursorBotId(id)) return CURSOR_BOT_NAME;
  if (isCoworkSystemId(id)) return COWORK_SYSTEM_NAME;
  return undefined;
}
