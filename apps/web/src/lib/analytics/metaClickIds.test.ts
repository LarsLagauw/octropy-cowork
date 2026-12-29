import { afterEach, describe, expect, it } from 'vitest';
import {
  appendMetaClickIds,
  metaClickHeaders,
  metaClickIds,
  rememberMetaClick,
} from './metaClickIds';
import { isProductionMetaHost } from './metaHost';

afterEach(() => {
  document.cookie = '_fbp=; expires=Thu, 01 Jan 1970 00:00:00 GMT; path=/';
  document.cookie = '_fbc=; expires=Thu, 01 Jan 1970 00:00:00 GMT; path=/';
});

describe('meta click ids', () => {
  it('reads production pixel cookies and ignores other hosts', () => {
    document.cookie = '_fbp=fb.1.2.3';
    document.cookie = '_fbc=fb.1.4.Ab';
    expect(metaClickIds('dev.cowork.local')).toEqual({});

    expect(metaClickIds('cowork.local')).toEqual({
      fbp: 'fb.1.2.3',
      fbc: 'fb.1.4.Ab',
    });

    const url = new URL('https://gateway.cowork.local/auth/login/sso');
    appendMetaClickIds(url, 'cowork.local');
    expect(url.searchParams.get('fbp')).toBe('fb.1.2.3');
    expect(url.searchParams.get('fbc')).toBe('fb.1.4.Ab');
    expect(metaClickHeaders('cowork.local')).toEqual({
      'X-Cowork-Fbp': 'fb.1.2.3',
      'X-Cowork-Fbc': 'fb.1.4.Ab',
    });
  });

  it('drops click ids that are not safe to forward', () => {
    document.cookie = '_fbp=fb.1.2.3%3Cscript%3E';
    expect(metaClickIds('www.cowork.local').fbp).toBeUndefined();
  });

  it('keeps the ad click from a landing url the pixel never saw', () => {
    rememberMetaClick('?fbclid=IwAR0abc_-1', 'dev.cowork.local');
    expect(metaClickIds('cowork.local').fbc).toBeUndefined();

    rememberMetaClick('?fbclid=%3Cscript%3E', 'cowork.local');
    expect(metaClickIds('cowork.local').fbc).toBeUndefined();

    rememberMetaClick('?utm_source=meta&fbclid=IwAR0abc_-1', 'cowork.local');
    const stored = metaClickIds('cowork.local').fbc;
    expect(stored).toMatch(/^fb\.1\.\d+\.IwAR0abc_-1$/);

    document.cookie = '_fbc=fb.1.111.IwAR0abc_-1';
    rememberMetaClick('?fbclid=IwAR0abc_-1', 'cowork.local');
    expect(metaClickIds('cowork.local').fbc).toBe('fb.1.111.IwAR0abc_-1');

    rememberMetaClick('?fbclid=IwAR9new', 'cowork.local');
    expect(metaClickIds('cowork.local').fbc).toMatch(/^fb\.1\.\d+\.IwAR9new$/);
  });
});

describe('production Meta pixel host', () => {
  it('allows only the production site', () => {
    expect(isProductionMetaHost('cowork.local')).toBe(true);
    expect(isProductionMetaHost('www.cowork.local')).toBe(true);
    for (const host of [
      'dev.cowork.local',
      'staging.cowork.local',
      'branch-abc-preview.cowork.local',
      'cowork-dev.zeta.health',
      'localhost',
    ]) {
      expect(isProductionMetaHost(host)).toBe(false);
    }
  });
});
