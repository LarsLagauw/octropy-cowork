import { describe, expect, it } from 'vitest';
import {
  joinedTeamName,
  PREFILL_CAP,
  prefillableTeammates,
  removeInviteSlot,
  validInviteEmails,
} from './team';

const contact = (email: string) => email;

describe('prefillableTeammates', () => {
  it('picks same-domain contacts, skipping the user and duplicates', () => {
    expect(
      prefillableTeammates({
        contacts: [
          contact('ada@cowork.local'),
          contact('grace@other.com'),
          contact('ada@cowork.local'),
          contact('me@cowork.local'),
          contact('alan@cowork.local'),
        ],
        domain: 'cowork.local',
        ownEmail: 'me@cowork.local',
      })
    ).toEqual(['ada@cowork.local', 'alan@cowork.local']);
  });

  it('pre-adds nothing without a suggested domain', () => {
    expect(
      prefillableTeammates({
        contacts: [contact('ada@gmail.com')],
        domain: undefined,
        ownEmail: 'me@gmail.com',
      })
    ).toEqual([]);
  });

  it('compares domain, self and duplicates case-insensitively while preserving the first address', () => {
    expect(
      prefillableTeammates({
        contacts: [
          'SELF@TEAM.EXAMPLE.COM',
          'First@team.example.com',
          'first@TEAM.example.com',
          'other@elsewhere.example.com',
        ],
        domain: 'TEAM.example.com',
        ownEmail: 'self@team.example.com',
      })
    ).toEqual(['First@team.example.com']);
  });

  it('caps how many teammates get pre-added', () => {
    const contacts = Array.from({ length: PREFILL_CAP + 3 }, (_, i) =>
      contact(`teammate${i}@cowork.local`)
    );
    expect(
      prefillableTeammates({
        contacts,
        domain: 'cowork.local',
        ownEmail: 'me@cowork.local',
      })
    ).toHaveLength(PREFILL_CAP);
  });
});

describe('removeInviteSlot', () => {
  it('drops the row at the index, keeping one empty row when the last goes', () => {
    expect(removeInviteSlot(['a@cowork.local', 'b@cowork.local', ''], 1)).toEqual([
      'a@cowork.local',
      '',
    ]);
    expect(removeInviteSlot(['a@cowork.local'], 0)).toEqual(['']);
  });
});

describe('validInviteEmails', () => {
  it('trims, dedupes, and drops blanks, junk, and the user themselves', () => {
    expect(
      validInviteEmails(
        [' ada@cowork.local ', 'ada@cowork.local', '', 'nope', 'me@cowork.local'],
        'me@cowork.local'
      )
    ).toEqual(['ada@cowork.local']);
  });
});

describe('joinedTeamName', () => {
  it('names a team someone else owns', () => {
    expect(
      joinedTeamName(
        [{ name: 'Northwind', ownerId: 'cowork|owner@example.com' }],
        'cowork|me@example.com'
      )
    ).toBe('Northwind');
  });

  it('names nothing for a team the viewer owns, or no team', () => {
    expect(
      joinedTeamName(
        [{ name: 'Mine', ownerId: 'cowork|me@example.com' }],
        'cowork|me@example.com'
      )
    ).toBeUndefined();
    expect(joinedTeamName([], 'cowork|me@example.com')).toBeUndefined();
  });
});
