import { isTauri } from './platform';

const Hosts = {
  Prod: 'cowork.local',
  Dev: 'dev.cowork.local',
  Staging: 'staging.cowork.local',
  Localhost: 'localhost',
  // The webview's own origin under the http asset scheme (e.g. Windows/Android),
  // where `window.location.hostname` is `tauri.localhost` rather than `localhost`.
  TauriLocalhost: 'tauri.localhost',
} as const;

function cleanHostname(hostname: string): string {
  // Strip only a leading `www.` (parity with the Rust `strip_prefix("www.")`);
  // a bare `replace('www.', '')` would also collapse a mid-string occurrence,
  // e.g. `cowork.www.com` -> `cowork.local`, letting a foreign host masquerade as
  // a Cowork one.
  return hostname.toLowerCase().replace(/^www\./, '');
}

export function isValidCoworkAppHostname(hostname: string): boolean {
  const current = cleanHostname(window.location.hostname);
  const target = cleanHostname(hostname);
  if (current === target) {
    return true;
  }
  if (
    (target === Hosts.Dev && current === Hosts.Localhost) ||
    (target === Hosts.Localhost && current === Hosts.Dev)
  ) {
    return true;
  }
  // On Tauri, window.location.hostname is 'localhost' (custom tauri:// scheme)
  // or 'tauri.localhost' (http asset scheme, e.g. Windows/Android), but Cowork
  // links are built with the real web origin (cowork.local, dev.cowork.local, or
  // staging.cowork.local). Accept any recognized Cowork host when running inside
  // the native Tauri app (mirrors APP_LINK_HOSTS on the Rust side).
  if (
    isTauri() &&
    (current === Hosts.Localhost || current === Hosts.TauriLocalhost)
  ) {
    return (
      target === Hosts.Prod || target === Hosts.Dev || target === Hosts.Staging
    );
  }
  return false;
}

type InternalAppLink = {
  path: string;
  query: string;
  fragment?: string;
};

/**
 * Parses an absolute URL pointing at the Cowork web app (e.g.
 * `https://cowork.local/app/channel/<id>?message=<id>`) into a router path, query
 * and fragment; a booking receipt link keeps its private token in the fragment.
 * Returns null for anything that is not a Cowork `/app` URL.
 *
 * The `/app` prefix is stripped because the Tauri router uses `/` as its
 * base (mirrors `CoworkScheme::from_url` on the Rust side).
 */
export function parseInternalAppLink(url: string): InternalAppLink | null {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  const pathname = parsed.pathname;
  if (pathname !== '/app' && !pathname.startsWith('/app/')) {
    return null;
  }
  if (!isValidCoworkAppHostname(parsed.hostname)) {
    return null;
  }
  return {
    path: pathname.slice('/app'.length) || '/',
    query: parsed.search.slice(1),
    fragment: parsed.hash.slice(1) || undefined,
  };
}
