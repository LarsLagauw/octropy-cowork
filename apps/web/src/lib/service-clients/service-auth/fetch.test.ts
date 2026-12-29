/**
 * @vitest-environment jsdom
 */

import { err, type Ok, ok } from 'neverthrow';
import { beforeEach, describe, expect, test, vi } from 'vitest';

const coworkApiToken = vi.fn();

vi.mock('./client', () => ({
  authServiceClient: { coworkApiToken },
  getExpiresAt: (token: string) => {
    try {
      const payload: unknown = JSON.parse(atob(token.split('.')[1]));
      if (
        typeof payload !== 'object' ||
        payload === null ||
        !('exp' in payload)
      ) {
        return 0;
      }

      const expValue = payload.exp;
      if (typeof expValue !== 'number' && typeof expValue !== 'string') {
        return 0;
      }

      const exp = Number(expValue) * 1000;
      return Number.isFinite(exp) ? exp : 0;
    } catch {
      return 0;
    }
  },
}));

function jwt(exp: unknown) {
  const payload = btoa(JSON.stringify({ exp }));
  return `header.${payload}.signature`;
}

describe('getCoworkApiToken', () => {
  beforeEach(() => {
    vi.resetModules();
    coworkApiToken.mockReset();
  });

  test('reuses an unexpired cached token', async () => {
    const token = jwt(Math.floor(Date.now() / 1000) + 3600);
    coworkApiToken.mockResolvedValue(ok({ cowork_api_token: token }));
    const { getCoworkApiToken } = await import('./fetch');

    await expect(getCoworkApiToken()).resolves.toBe(token);
    await expect(getCoworkApiToken()).resolves.toBe(token);

    expect(coworkApiToken).toHaveBeenCalledTimes(1);
  });

  test('refreshes an expired cached token', async () => {
    const expired = jwt(Math.floor(Date.now() / 1000) - 60);
    const fresh = jwt(Math.floor(Date.now() / 1000) + 3600);
    coworkApiToken
      .mockResolvedValueOnce(ok({ cowork_api_token: expired }))
      .mockResolvedValueOnce(ok({ cowork_api_token: fresh }));
    const { getCoworkApiToken } = await import('./fetch');

    await expect(getCoworkApiToken()).resolves.toBe(expired);
    await expect(getCoworkApiToken()).resolves.toBe(fresh);

    expect(coworkApiToken).toHaveBeenCalledTimes(2);
  });

  test('refreshes a cached token with a non-scalar exp', async () => {
    const malformed = jwt([Math.floor(Date.now() / 1000) + 3600]);
    const fresh = jwt(Math.floor(Date.now() / 1000) + 3600);
    coworkApiToken
      .mockResolvedValueOnce(ok({ cowork_api_token: malformed }))
      .mockResolvedValueOnce(ok({ cowork_api_token: fresh }));
    const { getCoworkApiToken } = await import('./fetch');

    await expect(getCoworkApiToken()).resolves.toBe(malformed);
    await expect(getCoworkApiToken()).resolves.toBe(fresh);

    expect(coworkApiToken).toHaveBeenCalledTimes(2);
  });

  test('deduplicates concurrent requests when the cache is empty', async () => {
    const token = jwt(Math.floor(Date.now() / 1000) + 3600);
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    coworkApiToken.mockImplementation(async () => {
      await gate;
      return ok({ cowork_api_token: token });
    });
    const { getCoworkApiToken } = await import('./fetch');

    const first = getCoworkApiToken();
    const second = getCoworkApiToken();

    expect(coworkApiToken).toHaveBeenCalledTimes(1);
    release();
    await expect(Promise.all([first, second])).resolves.toEqual([token, token]);
  });

  test('deduplicates concurrent refreshes of an expired cached token', async () => {
    const expired = jwt(Math.floor(Date.now() / 1000) - 60);
    const fresh = jwt(Math.floor(Date.now() / 1000) + 3600);
    coworkApiToken.mockResolvedValueOnce(ok({ cowork_api_token: expired }));
    const { getCoworkApiToken } = await import('./fetch');

    await expect(getCoworkApiToken()).resolves.toBe(expired);

    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    coworkApiToken.mockImplementationOnce(async () => {
      await gate;
      return ok({ cowork_api_token: fresh });
    });

    const first = getCoworkApiToken();
    const second = getCoworkApiToken();

    await Promise.resolve();
    expect(coworkApiToken).toHaveBeenCalledTimes(2);
    release();
    await expect(Promise.all([first, second])).resolves.toEqual([fresh, fresh]);
  });

  test('replacement login discards a cached token and fences an old token request', async () => {
    const old = jwt(Math.floor(Date.now() / 1000) + 3600);
    const next = jwt(Math.floor(Date.now() / 1000) + 7200);
    const held =
      Promise.withResolvers<Ok<{ cowork_api_token: string }, unknown>>();
    coworkApiToken
      .mockReturnValueOnce(held.promise)
      .mockResolvedValueOnce(ok({ cowork_api_token: next }));
    const { getCoworkApiToken, resetCoworkApiToken } = await import('./fetch');
    const obsolete = getCoworkApiToken();
    const rejected = expect(obsolete).rejects.toThrow(
      'Authentication session changed'
    );
    resetCoworkApiToken();
    await expect(getCoworkApiToken()).resolves.toBe(next);
    held.resolve(ok({ cowork_api_token: old }));
    await rejected;
    await expect(getCoworkApiToken()).resolves.toBe(next);
    expect(coworkApiToken).toHaveBeenCalledTimes(2);
    resetCoworkApiToken();
    coworkApiToken.mockResolvedValueOnce(ok({ cowork_api_token: old }));
    await expect(getCoworkApiToken()).resolves.toBe(old);
    expect(coworkApiToken).toHaveBeenCalledTimes(3);
  });

  test('does not dispatch an authenticated request after its token generation changes', async () => {
    const held =
      Promise.withResolvers<Ok<{ cowork_api_token: string }, unknown>>();
    coworkApiToken.mockReturnValueOnce(held.promise);
    const nativeFetch = vi.spyOn(globalThis, 'fetch');
    const { fetchWithAuth, resetCoworkApiToken } = await import('./fetch');
    const pending = fetchWithAuth('/user/get_names_with_email', {
      method: 'POST',
    });
    const rejected = expect(pending).rejects.toThrow(
      'Authentication session changed'
    );
    resetCoworkApiToken();
    held.resolve(
      ok({ cowork_api_token: jwt(Math.floor(Date.now() / 1000) + 3600) })
    );
    await rejected;
    expect(nativeFetch).not.toHaveBeenCalled();
    nativeFetch.mockRestore();
  });

  test('rejects an authenticated response that lands after session replacement', async () => {
    coworkApiToken.mockResolvedValue(
      ok({ cowork_api_token: jwt(Math.floor(Date.now() / 1000) + 3600) })
    );
    const entered = Promise.withResolvers<void>();
    const response = Promise.withResolvers<Response>();
    const nativeFetch = vi
      .spyOn(globalThis, 'fetch')
      .mockImplementationOnce(() => {
        entered.resolve();
        return response.promise;
      });
    try {
      const { fetchWithAuth, resetCoworkApiToken } = await import('./fetch');
      const pending = fetchWithAuth('/user/name');
      const rejected = expect(pending).rejects.toThrow(
        'Authentication session changed'
      );
      await entered.promise;
      resetCoworkApiToken();
      response.resolve(
        new Response(JSON.stringify({ first_name: 'Old private name' }), {
          status: 200,
          headers: { 'content-type': 'application/json' },
        })
      );
      await rejected;
    } finally {
      nativeFetch.mockRestore();
    }
  });

  test('does not permanently cache a rejected token request', async () => {
    const fresh = jwt(Math.floor(Date.now() / 1000) + 3600);
    coworkApiToken
      .mockResolvedValueOnce(
        err([{ code: 'UNAUTHORIZED' as const, message: 'Unauthorized access' }])
      )
      .mockResolvedValueOnce(ok({ cowork_api_token: fresh }));
    const { getCoworkApiToken } = await import('./fetch');

    await expect(getCoworkApiToken()).rejects.toBeDefined();
    await expect(getCoworkApiToken()).resolves.toBe(fresh);

    expect(coworkApiToken).toHaveBeenCalledTimes(2);
  });
});
