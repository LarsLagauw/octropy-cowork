import { describe, expect, it } from 'vitest';
import {
  attachCalendarCoworkCall,
  calendarGeneratedCoworkCallUrl,
  calendarCoworkCallUrl,
  coworkCallUrl,
  removeCalendarCoworkCall,
} from './cowork-call-link';

const URL = 'https://cowork.local/app/meet/8m8mGwzHqxzYjeIN5-nJRquRbzyTEhGF';
const SETUP_URL = URL.replace('/meet/', '/meet/join/');

describe('Cowork calendar call links', () => {
  it('recognizes shared links in invitations and drops autojoin parameters', () => {
    expect(
      calendarCoworkCallUrl({
        description: `<p>Join <a href="${URL}?join=true&amp;source=calendar">the call</a></p>`,
      })
    ).toBe(URL);
    expect(
      coworkCallUrl(
        'http://localhost:3003/app/meet/8m8mGwzHqxzYjeIN5-nJRquRbzyTEhGF'
      )
    ).toBe('http://localhost:3003/app/meet/8m8mGwzHqxzYjeIN5-nJRquRbzyTEhGF');
  });

  it('recognizes setup links and UUID links alongside saved legacy invitations', () => {
    for (const url of [
      SETUP_URL,
      'https://cowork.local/app/meet/join/01955c94-2576-7f3a-9d60-173d74b7f812',
      'https://cowork.local/meet/join/01955c94-2576-7f3a-9d60-173d74b7f812',
      URL,
    ]) {
      expect(
        calendarCoworkCallUrl({ location: `${url}/?source=calendar` })
      ).toBe(url);
    }
  });

  it('distinguishes generated invitation content from independently pasted Cowork URLs', () => {
    expect(
      calendarGeneratedCoworkCallUrl({
        location: URL,
        description: `<p>Related: ${URL}</p>`,
      })
    ).toBeUndefined();
    expect(
      calendarGeneratedCoworkCallUrl(
        attachCalendarCoworkCall({ description: '<p>Notes</p>' }, URL)
      )
    ).toBe(URL);
    expect(
      calendarGeneratedCoworkCallUrl({ description: `Join Cowork call: ${URL}` })
    ).toBe(URL);
  });
  it('rejects lookalike sites, credentials, unsafe protocols and malformed routes', () => {
    for (const candidate of [
      URL.replace('cowork.local', 'cowork.local.evil.test'),
      URL.replace('cowork.local', 'cowork.local@evil.test'),
      URL.replace('https:', 'javascript:'),
      URL.replace('https:', 'http:'),
      `${URL}/extra`,
      'https://cowork.local/app/meet/short',
      'https://cowork.local/app/meet/new',
      'https://cowork.local/app/meet/join',
      'https://cowork.local/app/meet/join/short',
      `${SETUP_URL}/extra`,
    ]) {
      expect(coworkCallUrl(candidate)).toBeUndefined();
    }
  });

  it('keeps notes and a physical room while adding a portable invitation link', () => {
    const content = attachCalendarCoworkCall(
      {
        description: '<p>Bring the roadmap.</p>',
        location: 'Room 2',
      },
      URL
    );
    expect(content.location).toBe('Room 2');
    expect(content.description).toContain('<p>Bring the roadmap.</p>');
    expect(content.description).toContain(`<a href="${URL}">${URL}</a>`);
    expect(calendarCoworkCallUrl(content)).toBe(URL);
  });

  it('does not duplicate the generated link when saving an existing or recurring call', () => {
    const initial = attachCalendarCoworkCall(
      { description: '<p>Notes</p>' },
      URL
    );
    expect(attachCalendarCoworkCall(initial, URL)).toEqual(initial);
    expect(removeCalendarCoworkCall(initial, URL)).toEqual({
      description: '<p>Notes</p>',
      location: '',
    });
  });

  it('replaces a generated legacy invitation with the setup link without losing notes', () => {
    const legacy = attachCalendarCoworkCall(
      { description: '<p>Notes</p>' },
      URL
    );
    const updated = attachCalendarCoworkCall(legacy, SETUP_URL, URL);
    expect(updated.location).toBe(SETUP_URL);
    expect(calendarCoworkCallUrl(updated)).toBe(SETUP_URL);
    expect(removeCalendarCoworkCall(updated, SETUP_URL)).toEqual({
      description: '<p>Notes</p>',
      location: '',
    });
  });

  it('hides a generated invitation with tracking parameters in its displayed URL', () => {
    const trackedUrl = `${URL}?join=true&amp;source=calendar`;
    expect(
      removeCalendarCoworkCall(
        {
          description: `<p>Agenda</p><p>Join Cowork call: <a href="${trackedUrl}">${trackedUrl}</a></p>`,
          location: 'Room 2',
        },
        URL
      )
    ).toEqual({ description: '<p>Agenda</p>', location: 'Room 2' });
  });

  it('hides generated Cowork invitations even when the series URL differs', () => {
    expect(
      removeCalendarCoworkCall(
        {
          description: `<p>Join Cowork call: <a href="${SETUP_URL}">${SETUP_URL}</a></p>`,
          location: 'Room 2',
        },
        URL
      ).description
    ).toBe('');
  });

  it('preserves independently authored call links and other description content', () => {
    const content = {
      description: `<p>Related call: <a href="${URL}">prior discussion</a></p>`,
      location: 'Room 2',
    };
    expect(removeCalendarCoworkCall(content, URL)).toEqual(content);
  });
});
