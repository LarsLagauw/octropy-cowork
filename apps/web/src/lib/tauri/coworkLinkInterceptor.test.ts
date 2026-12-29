// @vitest-environment jsdom

import { isTauri } from '@core/util/platform';
import { emit } from '@tauri-apps/api/event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { openCoworkLinkInApp } from './coworkLinkInterceptor';

vi.mock('@core/util/platform', () => ({
  isTauri: vi.fn(() => false),
}));

vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(() => Promise.resolve()),
}));

afterEach(() => {
  vi.mocked(isTauri).mockReturnValue(false);
  vi.mocked(emit).mockClear();
});

describe('openCoworkLinkInApp', () => {
  it('does nothing outside of Tauri', () => {
    expect(openCoworkLinkInApp('https://dev.cowork.local/app/component/abc')).toBe(
      false
    );
    expect(emit).not.toHaveBeenCalled();
  });

  it('emits a navigate event for app links under Tauri', () => {
    vi.mocked(isTauri).mockReturnValue(true);
    expect(
      openCoworkLinkInApp('https://cowork.local/app/channel/123?message=456')
    ).toBe(true);
    expect(emit).toHaveBeenCalledWith('navigate', {
      path: '/channel/123',
      query: 'message=456',
    });
  });

  it('opens a same-origin import link with its table and view parameters', () => {
    vi.mocked(isTauri).mockReturnValue(true);
    expect(
      openCoworkLinkInApp('/app/database/example?tableId=table&viewId=board')
    ).toBe(true);
    expect(emit).toHaveBeenCalledWith('navigate', {
      path: '/database/example',
      query: 'tableId=table&viewId=board',
    });
    expect(openCoworkLinkInApp('//example.test/app/database/example')).toBe(
      false
    );
  });

  it('keeps the private token of a booking receipt link', () => {
    vi.mocked(isTauri).mockReturnValue(true);
    expect(openCoworkLinkInApp('https://cowork.local/app/booking/123#token')).toBe(
      true
    );
    expect(emit).toHaveBeenCalledWith('navigate', {
      path: '/booking/123',
      query: '',
      fragment: 'token',
    });
  });

  it('leaves external links alone under Tauri', () => {
    vi.mocked(isTauri).mockReturnValue(true);
    expect(openCoworkLinkInApp('https://github.com/cowork')).toBe(false);
    expect(emit).not.toHaveBeenCalled();
  });

  it('falls back to the system browser when the navigate event fails to dispatch', async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    vi.mocked(emit).mockRejectedValueOnce(new Error('ipc down'));
    const openSpy = vi.spyOn(window, 'open').mockReturnValue(null);

    expect(openCoworkLinkInApp('https://cowork.local/app/channel/123')).toBe(true);
    // The window.open fallback runs in the emit-rejection microtask.
    await vi.waitFor(() =>
      expect(openSpy).toHaveBeenCalledWith(
        'https://cowork.local/app/channel/123',
        '_blank',
        'noopener,noreferrer'
      )
    );

    openSpy.mockRestore();
  });
});
