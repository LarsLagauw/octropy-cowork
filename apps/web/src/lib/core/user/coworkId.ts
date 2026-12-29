/**
 * Branded type for CoworkId strings.
 * Format: `cowork|email@domain.com`
 */
declare const CoworkIdBrand: unique symbol;
export type CoworkId = string & { readonly [CoworkIdBrand]: never };

/**
 * Type guard to check if a string is a valid CoworkId.
 */
export function isCoworkId(str: string): str is CoworkId {
  return str.startsWith('cowork|') && str.slice('cowork|'.length).includes('@');
}

/**
 * Attempts to parse a string as a CoworkId.
 * Returns the CoworkId if valid, undefined otherwise.
 */
export function tryCoworkId(str: string): CoworkId | undefined {
  return isCoworkId(str) ? str : undefined;
}

/**
 * Extracts the email from a CoworkId.
 */
export function coworkIdToEmail(id: CoworkId): string {
  return id.slice('cowork|'.length);
}

/**
 * Creates a CoworkId from an email address.
 * Returns undefined if the email is invalid.
 */
export function emailToCoworkId(email: string): CoworkId | undefined {
  if (!email.includes('@')) {
    return undefined;
  }
  return `cowork|${email}` as CoworkId;
}
