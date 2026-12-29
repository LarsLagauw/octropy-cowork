/**
 * Where the app's APIs are: everything is served by the app itself, on this computer, from the
 * origin the page came from. Upstream's hosted services are never contacted.
 */

const origin = globalThis.location?.origin ?? 'http://127.0.0.1';
const socket = origin.replace(/^http/, 'ws');

export const SERVER_HOSTS: Record<
  | 'auth-service'
  | 'auth-logout'
  | 'pdf-service'
  | 'document-storage-service'
  | 'websocket-service'
  | 'cognition-service'
  | 'connection-gateway'
  | 'notification-service'
  | 'static-file'
  | 'unfurl-service'
  | 'contacts'
  | 'email-service'
  | 'calendar-service'
  | 'image-proxy-service'
  | 'scheduled-action'
  | 'agent-harness'
  | 'preview'
  | 'agent-git',
  string
> & { flagpig?: string } = {
  'auth-service': `${origin}/auth`,
  'auth-logout': `${origin}/app/`,
  'pdf-service': `${origin}/pdf`,
  'document-storage-service': `${origin}/dss`,
  'websocket-service': `${socket}/websocket`,
  'cognition-service': `${origin}/cognition`,
  'connection-gateway': `${socket}/connection-gateway`,
  'notification-service': `${origin}/notification`,
  'static-file': `${origin}/static-file`,
  'unfurl-service': `${origin}/unfurl`,
  contacts: `${origin}/contacts`,
  'email-service': `${origin}/email`,
  'calendar-service': `${origin}/calendar`,
  'image-proxy-service': `${origin}/image-proxy`,
  'scheduled-action': `${origin}/scheduled-action`,
  'agent-harness': `${origin}/agent-harness`,
  preview: `${origin}/preview`,
  'agent-git': `${origin}/agent-git`,
};

export const SYNC_SERVICE_HOSTS = {
  worker: `${origin}/sync`,
  ws: `${socket}/sync`,
};

/** There is no stack proxy with its own cookie rules here. */
export function usesLocalStackProxy(): boolean {
  return false;
}

export const SYNC_PERMISSION_TOKEN_DSS_HOST =
  SERVER_HOSTS['document-storage-service'];

export const NATIVE_SESSION_SERVICE_URLS: string[] = [];

export const EMAIL_SERVICE_EMBEDDED_HOSTS: readonly string[] = [
  SERVER_HOSTS['email-service'],
];

/** Creates endpoint URL for accessing a static file by its ID */
export function staticFileIdEndpoint(id: string): string {
  return `${SERVER_HOSTS['static-file']}/file/${id}`;
}

/** A static-file reference consumed by a backend, outside the browser proxy. */
export function staticFileReferenceEndpoint(id: string): string {
  return staticFileIdEndpoint(id);
}

type StaticFileSize = 'small' | 'medium';

const staticFileSizes: Record<StaticFileSize, number> = {
  small: 320,
  medium: 1080,
};

export function staticFileSizedEndpoint(
  id: string,
  size: StaticFileSize
): string {
  return `${staticFileIdEndpoint(id)}?size=${staticFileSizes[size]}`;
}

export function staticFileSizedUrl(url: string, size: StaticFileSize): string {
  // Embedded and local previews are not image-service URLs. A query string
  // changes their contents instead of requesting a resized image.
  if (url.startsWith('data:') || url.startsWith('blob:')) return url;
  return `${url}?size=${staticFileSizes[size]}`;
}
