import { describe, expect, it } from 'vitest';
import { parseActor } from './actor';

describe('parseActor', () => {
  it('parses users from cowork ids', () => {
    expect(parseActor('cowork|sarah@example.com')).toEqual({
      kind: 'user',
      id: 'cowork|sarah@example.com',
    });
  });

  it('parses bots from bot principals', () => {
    expect(parseActor('bot|00000000-0000-0000-0000-00000000a1a1')).toEqual({
      kind: 'bot',
      botId: '00000000-0000-0000-0000-00000000a1a1',
    });
  });

  it('keeps anything else raw', () => {
    expect(parseActor('system:nightly')).toEqual({
      kind: 'unknown',
      raw: 'system:nightly',
    });
    expect(parseActor('bot|')).toEqual({ kind: 'unknown', raw: 'bot|' });
    expect(parseActor('cowork|no-at-sign')).toEqual({
      kind: 'unknown',
      raw: 'cowork|no-at-sign',
    });
  });
});
