import { type CoworkId, coworkIdToEmail } from './coworkId';
import type { UserNameItem } from './types';

/** An agent account's reserved placeholder is never shown or copied. */
export function isPlaceholderAddress(email: string): boolean {
  return /\.invalid$/i.test(email.trim());
}

/**
 * A person's address comes from their ID. An agent account only has an
 * address to show once the server supplies its mailbox address.
 */
export function shownEmail(
  id: CoworkId,
  name?: Pick<UserNameItem, 'email'>
): string | undefined {
  const fromId = coworkIdToEmail(id);
  if (!isPlaceholderAddress(fromId)) return fromId;

  const served = name?.email;
  if (!served || isPlaceholderAddress(served)) return undefined;
  return served;
}
