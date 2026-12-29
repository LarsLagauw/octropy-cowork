import { cleanup, render } from '@solidjs/testing-library';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { EntityEmailParticipants } from '../extractors/entity-email-participants';
import type { EmailEntity } from '../types/entity';

// The viewer's address book knows notifications@cal.com as "Nathan Flurry"
// (the first person who booked through it) and wolf@cowork.local as a Cowork user.
const addressBook: Record<string, string> = {
  'cowork|notifications@cal.com': 'Nathan Flurry',
  'cowork|wolf@cowork.local': 'Wolf Ryan',
};

vi.mock('@core/user', () => ({
  emailToCoworkId: (email: string) => `cowork|${email.toLowerCase()}`,
  getDisplayName: (id: string) => addressBook[id] ?? id.replace('cowork|', ''),
}));
vi.mock('@core/context/user', () => ({
  useEmail: () => () => 'teo@cowork.local',
}));
vi.mock('@queries/email/link', () => ({
  useEmailLinksQuery: () => ({
    isPending: false,
    data: {
      links: [{ id: 'outlook', email_address: 'owner@tenant.example.com' }],
    },
  }),
}));
vi.mock('@core/component/HoverCard', () => ({
  HoverCard: (props: { trigger: unknown }) => <>{props.trigger}</>,
}));
vi.mock('@core/component/UserTooltip', () => ({
  UserTooltip: () => null,
}));
vi.mock('@core/component/Toast/Toast', () => ({
  toast: { success: () => {} },
}));
vi.mock(
  '@core/component/LexicalMarkdown/component/core/StaticMarkdown',
  () => ({
    StaticMarkdown: (props: { markdown: string }) => <>{props.markdown}</>,
  })
);
vi.mock('@core/component/LexicalMarkdown/theme', () => ({
  unifiedListMarkdownTheme: {},
}));

afterEach(cleanup);

const emailEntity = (
  participants: NonNullable<EmailEntity['participants']>,
  linkId?: string
): EmailEntity =>
  ({
    id: 'thread-1',
    type: 'email',
    name: 'Subject',
    participants,
    linkId,
  }) as unknown as EmailEntity;

describe('EntityEmailParticipants', () => {
  it('shows the From display name of the message, not the address-book name of a shared sender', () => {
    const { container } = render(() => (
      <EntityEmailParticipants
        entity={emailEntity([
          { email: 'notifications@cal.com', name: 'Cal.com' },
        ])}
      />
    ));

    expect(container.textContent).toBe('Cal.com');
  });

  it('keeps distinct From names apart for messages from the same shared address', () => {
    const { container } = render(() => (
      <EntityEmailParticipants
        entity={emailEntity([
          { email: 'notifications@cal.com', name: 'Cal.com' },
          { email: 'notifications@cal.com', name: 'Nathan Flurry' },
        ])}
      />
    ));

    expect(container.textContent).toBe('Cal.com, Nathan');
  });

  it('falls back to the Cowork display name when the message carries no From name', () => {
    const { container } = render(() => (
      <EntityEmailParticipants
        entity={emailEntity([{ email: 'wolf@cowork.local' }])}
      />
    ));

    expect(container.textContent).toBe('Wolf Ryan');
  });

  it('falls back to the address local part when neither source has a name', () => {
    const { container } = render(() => (
      <EntityEmailParticipants
        entity={emailEntity([{ email: 'someone@example.com' }])}
      />
    ));

    expect(container.textContent).toBe('someone');
  });

  it('ignores names that are just an email address', () => {
    const { container } = render(() => (
      <EntityEmailParticipants
        entity={emailEntity([
          { email: 'notifications@cal.com', name: 'notifications@cal.com' },
        ])}
      />
    ));

    expect(container.textContent).toBe('Nathan Flurry');
  });

  it("treats the row's inbox address, not the Cowork login, as me", () => {
    const { container } = render(() => (
      <EntityEmailParticipants
        entity={emailEntity(
          [{ email: 'owner@tenant.example.com', name: 'Riley Park' }],
          'outlook'
        )}
      />
    ));

    expect(container.textContent).toBe('me');
  });

  it("recognizes the row's inbox address whatever its case", () => {
    const { container } = render(() => (
      <EntityEmailParticipants
        entity={emailEntity(
          [
            { email: 'Owner@Tenant.example.com', name: 'Riley Park' },
            { email: 'wolf@cowork.local' },
          ],
          'outlook'
        )}
      />
    ));

    expect(container.textContent).toBe('Wolf Ryan');
  });
});
