import { CODEX_BOT_ID } from '@core/constant/codexAgent';
import { CURSOR_BOT_ID } from '@core/constant/cursorAgent';
import { COWORK_CODER_BOT_ID } from '@core/constant/coworkCoder';
import { COWORK_NEW_BOT_ID } from '@core/constant/coworkNew';

/** Bots whose sessions run where Cowork hosts them, whatever slug they carry. */
const FIXED_RUNTIME_BOT_IDS: ReadonlySet<string> = new Set([
  COWORK_CODER_BOT_ID,
  CURSOR_BOT_ID,
  CODEX_BOT_ID,
  COWORK_NEW_BOT_ID,
]);

/** Harness slugs of runtimes Cowork hosts. */
const HOSTED_HARNESSES: ReadonlySet<string> = new Set([
  'cursor',
  'codex-cloud',
  'in-memory',
  'cowork-inmem',
]);

/**
 * Whether a session's agent runs on a machine its operator hosts (a paired
 * machine, or another runtime that dials in), as the server decides it
 * (`agent_session_core::sharing::runs_on_machine`). Such a session can only
 * be shared publicly as view-only.
 */
export function sessionRunsOnMachine(session: {
  botId: string;
  harness: string;
}): boolean {
  if (FIXED_RUNTIME_BOT_IDS.has(session.botId)) return false;
  return !HOSTED_HARNESSES.has(session.harness);
}

/** Why a public link on such a session offers only view access. */
export const MACHINE_SESSION_PUBLIC_LINK_REASON =
  'Sessions that run on a machine can only be shared publicly as view-only. Share it with your team or a channel to let others edit.';
