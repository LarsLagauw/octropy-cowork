import { getDisplayName } from './displayName';
import { tryCoworkId } from './coworkId';
import type { IUser } from './types';

// TODO: consolidate idToEmail, see idToEmail in email.ts
/**
 * Converts a user id to an email address.
 * @deprecated Use `coworkIdToEmail` with a validated `CoworkId` instead.
 */
export function idToEmail(id: string): string {
  return id.replace('cowork|', '');
}

/**
 * Converts an email address to a user id.
 * @deprecated Use `emailToCoworkId` instead for type-safe CoworkId creation.
 */
export function emailToId(email: string): string {
  return `cowork|${email}`;
}

export function idToDisplayName(id: string): string {
  return getDisplayName(tryCoworkId(id), {
    emailFallback: 'local-part',
  });
}

export function channelParticipantInfo(participant: {
  user_id: string;
}): IUser {
  const id = participant.user_id;
  return {
    id,
    email: idToEmail(id),
    name: idToDisplayName(id),
  };
}
