import { describe, expect, it, vi } from 'vitest';
import {
  parseCoworkAppUrl,
  parsePastedGithubPrUrl,
  resolvePastedCoworkAppUrl,
} from './textPastePlugin';

// Keep the parser tests independent of application boot and editor UI wiring.
vi.mock('@core/internal/BlockLoader', () => ({}));
vi.mock('../../utils', () => ({}));
vi.mock('../mentions', () => ({}));
vi.mock('@queries/storage/pr-mention', () => ({}));

const sessionId = '019507e8-14a3-7bc1-8610-419f16bd03a8';

describe('parseCoworkAppUrl', () => {
  it.each(['agents', 'agent'])(
    'recognizes %s session links as agent mentions',
    (route) => {
      expect(
        parseCoworkAppUrl(
          `https://dev.cowork.local/app/${route}/${sessionId}?message=target&referral_code=ignored`
        )
      ).toEqual({
        isValid: true,
        id: sessionId,
        block: 'agent',
        params: { message: 'target' },
      });
    }
  );

  it.each(['md', 'channel', 'task', 'pr', 'initiative', 'pipeline'])(
    'preserves existing %s links',
    (block) => {
      expect(
        parseCoworkAppUrl(`https://dev.cowork.local/app/${block}/${sessionId}`)
      ).toEqual({ isValid: true, id: sessionId, block, params: {} });
    }
  );

  it('preserves tableId, viewId, and rowId on pasted database row links', () => {
    const tableId = '019507e8-14a3-7bc1-8610-419f16bd03a9';
    const viewId = '019507e8-14a3-7bc1-8610-419f16bd03aa';
    const rowId = '019507e8-14a3-7bc1-8610-419f16bd03ab';
    expect(
      parseCoworkAppUrl(
        `https://dev.cowork.local/app/database/${sessionId}?tableId=${tableId}&viewId=${viewId}&rowId=${rowId}`
      )
    ).toEqual({
      isValid: true,
      id: sessionId,
      block: 'database',
      params: { tableId, viewId, rowId },
    });
  });

  it('does not treat a legacy first pane as a complete legacy link', () => {
    expect(
      parseCoworkAppUrl(
        `https://dev.cowork.local/app/md/${sessionId}/~/drive/pdf/${sessionId}`
      ).isValid
    ).toBe(false);
  });

  it.each([
    'https://dev.cowork.local/app/agents',
    'https://dev.cowork.local/app/agents/not-a-uuid',
    `https://example.com/app/agents/${sessionId}`,
    `https://dev.cowork.local/app/unknown-route/${sessionId}`,
  ])('does not convert invalid or foreign links: %s', (url) => {
    expect(parseCoworkAppUrl(url).isValid).toBe(false);
  });
});

describe('route-aware paste resolver', () => {
  const resolveAppLink = vi.fn(() => ({
    id: sessionId,
    block: 'md' as const,
    params: {},
  }));

  it('uses the app resolver for routed links', () => {
    const url = `https://dev.cowork.local/app/drive/md/${sessionId}`;
    expect(resolvePastedCoworkAppUrl(url, resolveAppLink)).toEqual({
      id: sessionId,
      block: 'md',
      params: {},
    });
    expect(resolveAppLink).toHaveBeenCalledWith(url);
  });

  it('preserves legacy query parameters without consulting the app resolver', () => {
    resolveAppLink.mockClear();
    expect(
      resolvePastedCoworkAppUrl(
        `https://dev.cowork.local/app/md/${sessionId}?comment_id=target`,
        resolveAppLink
      )
    ).toEqual({
      isValid: true,
      id: sessionId,
      block: 'md',
      params: { comment_id: 'target' },
    });
    expect(resolveAppLink).not.toHaveBeenCalled();
  });

  it.each([
    ['call', 'call'],
    ['pr', 'pr'],
    ['agents', 'agent'],
  ])(
    'keeps legacy /app/%s links ahead of the route resolver',
    (route, block) => {
      resolveAppLink.mockClear();
      expect(
        resolvePastedCoworkAppUrl(
          `https://dev.cowork.local/app/${route}/${sessionId}`,
          resolveAppLink
        )
      ).toEqual({ isValid: true, id: sessionId, block, params: {} });
      expect(resolveAppLink).not.toHaveBeenCalled();
    }
  );

  it('delegates a copied layout with a legacy first pane to the route resolver', () => {
    const url = `https://dev.cowork.local/app/md/${sessionId}/~/drive/pdf/${sessionId}`;
    const resolveLayout = vi.fn(() => ({
      id: sessionId,
      block: 'pdf' as const,
      params: {},
    }));
    expect(resolvePastedCoworkAppUrl(url, resolveLayout)).toEqual({
      id: sessionId,
      block: 'pdf',
      params: {},
    });
    expect(resolveLayout).toHaveBeenCalledWith(url);
  });

  it('leaves unknown links unconverted without an app resolver', () => {
    expect(
      resolvePastedCoworkAppUrl(
        `https://dev.cowork.local/app/drive/md/${sessionId}`
      )
    ).toBeUndefined();
  });
});

describe('parsePastedGithubPrUrl', () => {
  it.each([
    'https://github.com/LarsLagauw/octropy-cowork/pull/7870',
    'https://www.github.com/LarsLagauw/octropy-cowork/pull/7870',
    '  https://github.com/LarsLagauw/octropy-cowork/pull/7870\n',
    'https://github.com/LarsLagauw/octropy-cowork/pull/7870/files',
    'https://github.com/LarsLagauw/octropy-cowork/pull/7870/files?w=1#diff-abc',
    'http://github.com/LarsLagauw/octropy-cowork/pull/7870',
  ])('recognizes %s', (url) => {
    expect(parsePastedGithubPrUrl(url)).toEqual({
      owner: 'cowork',
      repo: 'cowork',
      number: 7870,
    });
  });

  it.each([
    'https://github.com/LarsLagauw/octropy-cowork/issues/7870',
    'https://github.com/LarsLagauw/octropy-cowork/pull/',
    'https://github.com/LarsLagauw/octropy-cowork/pull/0',
    'https://github.com/LarsLagauw/octropy-cowork/pull/7870abc',
    'https://github.example.com/LarsLagauw/octropy-cowork/pull/7870',
    'https://gist.github.com/LarsLagauw/octropy-cowork/pull/7870',
    'see https://github.com/LarsLagauw/octropy-cowork/pull/7870',
    'https://github.com/LarsLagauw/octropy-cowork/pull/7870 and more',
    'github.com/LarsLagauw/octropy-cowork/pull/7870',
  ])('ignores %s', (text) => {
    expect(parsePastedGithubPrUrl(text)).toBeNull();
  });
});
