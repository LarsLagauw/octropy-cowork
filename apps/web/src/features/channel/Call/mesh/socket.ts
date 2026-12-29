/**
 * The page's one connection to the calls part of the app on this computer
 * (`/cowork/calls/ws`): call events, who is in the call, and the signalling
 * between webviews.
 */
import type { FromWebsocketMessage } from '@service-connection/websocket';
import { onCleanup } from 'solid-js';

type Listener = (frame: FromWebsocketMessage) => void;

const listeners = new Set<Listener>();
const opened = new EventTarget();
let socket: WebSocket | undefined;

function connect() {
  if (socket || typeof WebSocket === 'undefined') return;
  const scheme = location.protocol === 'https:' ? 'wss' : 'ws';
  const next = new WebSocket(`${scheme}://${location.host}/cowork/calls/ws`);
  socket = next;
  next.onopen = () => opened.dispatchEvent(new Event('open'));
  next.onmessage = (event) => {
    const frame = JSON.parse(event.data) as FromWebsocketMessage;
    for (const listener of [...listeners]) listener(frame);
  };
  next.onclose = () => {
    socket = undefined;
    if (listeners.size) setTimeout(connect, 1_000);
  };
}

/** Every frame from the app, until the returned function is called. */
export function onCallFrame(listener: Listener): () => void {
  listeners.add(listener);
  connect();
  return () => listeners.delete(listener);
}

export function sendCallFrame(frame: object) {
  if (socket?.readyState === WebSocket.OPEN) socket.send(JSON.stringify(frame));
}

// The same two shapes the connection gateway offers, for `call-events`.
export function createConnectionWebsocketEffect(listener: Listener) {
  onCleanup(onCallFrame(listener));
}

type OpenListener = (...args: unknown[]) => void;

export const ws = {
  addEventListener: (type: string, listener: OpenListener) =>
    opened.addEventListener(type, listener),
  removeEventListener: (type: string, listener: OpenListener) =>
    opened.removeEventListener(type, listener),
};
