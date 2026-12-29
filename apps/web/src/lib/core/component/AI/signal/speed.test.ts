import { afterEach, expect, it, vi } from 'vitest';

afterEach(() => {
  localStorage.clear();
  vi.resetModules();
});

it('carries the old fast-mode switch over as the fastest tier', async () => {
  localStorage.setItem('cowork:ai-fast-mode', 'true');
  const { preferredSpeed, setPreferredSpeed } = await import('./speed');
  expect(preferredSpeed()).toBe('ultrafast');
  setPreferredSpeed('priority');
  expect(localStorage.getItem('cowork:ai-speed')).toBe('priority');
  expect(localStorage.getItem('cowork:ai-fast-mode')).toBeNull();
});

it('ignores an unknown stored tier', async () => {
  localStorage.setItem('cowork:ai-speed', 'warp');
  const { preferredSpeed } = await import('./speed');
  expect(preferredSpeed()).toBe('standard');
});

it('counts explicit speed picks even when the tier returns to its original value', async () => {
  const { preferredSpeedRevision, setPreferredSpeed } = await import('./speed');
  const before = preferredSpeedRevision();
  setPreferredSpeed('ultrafast');
  setPreferredSpeed('standard');
  expect(preferredSpeedRevision()).toBe(before + 2);
});
