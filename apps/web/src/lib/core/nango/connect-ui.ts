/**
 * Connecting a third party's account went through a hosted service this app
 * does not have, and whose browser library is not under an open licence.
 */

export type NangoConnectEvent =
  /** The connection was made; the server still has to see it. */
  | { type: 'success'; connectionId: string }
  /** Something failed inside the flow. */
  | { type: 'error' }
  /** The user closed it. */
  | { type: 'close' };

export type NangoConnectUI = {
  /** Remove it and stop listening for events. */
  close: () => void;
};

/** Always fails: there is nothing here to connect to. */
export async function openNangoConnectUI(_options: {
  token: string;
  onEvent: (event: NangoConnectEvent) => void;
  container?: HTMLElement;
}): Promise<NangoConnectUI> {
  throw new Error('Connecting other accounts is not part of this app.');
}
