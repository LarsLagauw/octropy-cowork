import { isTauri } from '@core/util/platform';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { parseInternalAppLink } from './coworkAppUrl';

vi.mock('@core/util/platform', () => ({
  isTauri: vi.fn(() => false),
}));

afterEach(() => {
  vi.mocked(isTauri).mockReturnValue(false);
});

// jsdom's window.location.hostname is 'localhost', which
// isValidCoworkAppHostname pairs with dev.cowork.local outside of Tauri.
describe('parseInternalAppLink', () => {
  it('parses a cowork app link into path and query', () => {
    expect(
      parseInternalAppLink('https://dev.cowork.local/app/component/abc?foo=bar')
    ).toEqual({ path: '/component/abc', query: 'foo=bar' });
  });

  it('keeps the fragment of a booking receipt link', () => {
    expect(
      parseInternalAppLink('https://dev.cowork.local/app/booking/abc#token')
    ).toEqual({ path: '/booking/abc', query: '', fragment: 'token' });
  });

  it('maps a bare /app path to the router root', () => {
    expect(parseInternalAppLink('https://dev.cowork.local/app')).toEqual({
      path: '/',
      query: '',
    });
  });

  it('accepts same-host links', () => {
    expect(
      parseInternalAppLink('http://localhost:3000/app/channel/123')
    ).toEqual({ path: '/channel/123', query: '' });
  });

  it('strips a www prefix from the hostname', () => {
    expect(parseInternalAppLink('https://www.dev.cowork.local/app/x')).toEqual({
      path: '/x',
      query: '',
    });
  });

  it('does not treat a mid-string www. as a cowork host', () => {
    // Only a leading `www.` is stripped, so `cowork.www.com` (a subdomain of
    // the foreign `www.com`) must not collapse to `cowork.local`. Checked under
    // Tauri, where localhost is paired with the prod/dev/staging hosts.
    vi.mocked(isTauri).mockReturnValue(true);
    expect(
      parseInternalAppLink('https://cowork.www.com/app/component/abc')
    ).toBeNull();
  });

  it('rejects non-/app paths on a cowork host', () => {
    expect(parseInternalAppLink('https://dev.cowork.local/pricing')).toBeNull();
    expect(parseInternalAppLink('https://dev.cowork.local/apple')).toBeNull();
  });

  it('rejects /app paths on foreign hosts', () => {
    expect(
      parseInternalAppLink('https://evil.com/app/component/abc')
    ).toBeNull();
  });

  it('rejects prod cowork links outside of Tauri when not on cowork.local', () => {
    expect(
      parseInternalAppLink('https://cowork.local/app/component/abc')
    ).toBeNull();
  });

  it('accepts prod cowork links under Tauri', () => {
    vi.mocked(isTauri).mockReturnValue(true);
    expect(parseInternalAppLink('https://cowork.local/app/component/abc')).toEqual(
      {
        path: '/component/abc',
        query: '',
      }
    );
  });

  it('accepts staging cowork links under Tauri', () => {
    vi.mocked(isTauri).mockReturnValue(true);
    expect(
      parseInternalAppLink('https://staging.cowork.local/app/component/abc')
    ).toEqual({
      path: '/component/abc',
      query: '',
    });
  });

  it('accepts cowork links under Tauri when served from tauri.localhost', () => {
    // Under the http asset scheme (e.g. Windows/Android) the webview origin is
    // tauri.localhost, not localhost.
    vi.mocked(isTauri).mockReturnValue(true);
    const original = window.location;
    Object.defineProperty(window, 'location', {
      configurable: true,
      value: { hostname: 'tauri.localhost' },
    });
    try {
      expect(
        parseInternalAppLink('https://cowork.local/app/component/abc')
      ).toEqual({ path: '/component/abc', query: '' });
    } finally {
      Object.defineProperty(window, 'location', {
        configurable: true,
        value: original,
      });
    }
  });

  it('rejects invalid urls', () => {
    expect(parseInternalAppLink('not a url')).toBeNull();
    expect(parseInternalAppLink('/app/component/abc')).toBeNull();
  });
});
