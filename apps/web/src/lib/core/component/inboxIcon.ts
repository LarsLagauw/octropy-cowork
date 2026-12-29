import type { UserIconProps } from '@core/component/UserIcon';
import { emailToCoworkId } from '@core/user';

// Resolve an inbox's identity from its own address, not the link's cowork_id:
// an own secondary inbox shares the parent account's cowork_id, so keying on the
// address gives each inbox its own name and icon.
export function inboxIconProps(emailAddress: string): UserIconProps {
  const coworkId = emailToCoworkId(emailAddress);
  return coworkId ? { id: coworkId } : { email: emailAddress };
}
