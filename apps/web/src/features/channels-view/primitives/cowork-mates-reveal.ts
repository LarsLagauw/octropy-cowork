import { createSignal } from 'solid-js';

const [pending, setPending] = createSignal(false);

/**
 * A one-shot request, from the Agents view's hint, that Chat's Cowork mates
 * section open and scroll into view the next time it is on screen.
 */
export const coworkMatesRevealRequest = {
  pending,
  request: () => setPending(true),
  clear: () => setPending(false),
};
