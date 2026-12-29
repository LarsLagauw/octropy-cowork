import { emailDomain } from './team';

const COWORK_STAFF_DOMAIN = 'cowork.local';

/** Whether the address belongs to a Cowork staff account (`@cowork.local`). */
export function isCoworkStaffEmail(address: string | undefined): boolean {
  return emailDomain(address) === COWORK_STAFF_DOMAIN;
}

/** Whether this account gets the staff Bypass button on the onboarding flow. */
export function canBypassOnboarding(address: string | undefined): boolean {
  return isCoworkStaffEmail(address?.trim());
}
