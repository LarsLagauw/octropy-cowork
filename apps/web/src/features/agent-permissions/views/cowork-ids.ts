import { COWORK_AGENT_BOT_ID } from '@core/constant/coworkAgent';
import { COWORK_NEW_BOT_ID } from '@core/constant/coworkNew';
import type { CoworkIds } from '../core/policy-source';

/** Cowork's persona row on the Agents page and the bot policies key it by. */
export const COWORK_IDS: CoworkIds = {
  persona: COWORK_AGENT_BOT_ID,
  agent: COWORK_NEW_BOT_ID,
};
