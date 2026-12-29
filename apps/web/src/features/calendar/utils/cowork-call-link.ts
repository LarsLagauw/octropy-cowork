interface CalendarCallContent {
  conferenceUrl?: string | null;
  location?: string | null;
  description?: string | null;
}

/** Accept only Cowork meeting links, including local development links. */
export function coworkCallUrl(value: string): string | undefined {
  try {
    const url = new URL(value);
    const local =
      url.hostname === 'localhost' ||
      url.hostname.endsWith('.localhost') ||
      url.hostname === '127.0.0.1';
    if (
      (url.protocol !== 'https:' && !(local && url.protocol === 'http:')) ||
      (!local &&
        url.hostname !== 'cowork.local' &&
        url.hostname !== 'dev.cowork.local') ||
      url.username ||
      url.password ||
      !/^\/(?:app\/)?meet\/(?:join\/)?[A-Za-z0-9_-]{16,128}\/?$/.test(
        url.pathname
      )
    ) {
      return undefined;
    }
    url.search = '';
    url.hash = '';
    url.pathname = url.pathname.replace(/\/$/, '');
    return url.toString();
  } catch {
    return undefined;
  }
}

/** The shared meeting travels in ordinary calendar fields and external invites. */
export function calendarCoworkCallUrl(event: CalendarCallContent) {
  for (const content of [
    event.conferenceUrl,
    event.location,
    event.description,
  ]) {
    for (const candidate of content?.match(/https?:\/\/[^\s<>"']+/gi) ?? []) {
      const url = coworkCallUrl(candidate.replace(/&amp;/g, '&'));
      if (url) return url;
    }
  }
  return undefined;
}

/** Only generated invitation paragraphs identify a call owned by the composer. */
export function calendarGeneratedCoworkCallUrl(event: CalendarCallContent) {
  const description = event.description ?? '';
  const paragraphs =
    description.match(/<(p|div)\b[^>]*>(?:(?!<(?:p|div)\b)[\s\S])*?<\/\1>/gi) ??
    description.split(/\r?\n/);
  for (const paragraph of paragraphs) {
    const url = calendarCoworkCallUrl({ description: paragraph });
    if (!url) continue;
    const text = paragraph
      .replace(/<[^>]+>/g, '')
      .replace(/&amp;/g, '&')
      .trim();
    const textUrl = text.match(/^Join Cowork call:\s*(\S+)$/i)?.[1];
    if (textUrl && coworkCallUrl(textUrl) === url) return url;
  }
  return undefined;
}

/** Remove only the paragraph generated for this meeting, preserving user text. */
export function removeCalendarCoworkCall(
  content: Pick<CalendarCallContent, 'description' | 'location'>,
  existingUrl: string | undefined
) {
  const description = content.description ?? '';
  const location = content.location ?? '';
  if (!existingUrl) return { description, location };
  return {
    description: description
      .replace(
        /<(p|div)\b[^>]*>(?:(?!<(?:p|div)\b)[\s\S])*?<\/\1>/gi,
        (paragraph) => {
          const text = paragraph
            .replace(/<[^>]+>/g, '')
            .replace(/&amp;/g, '&')
            .trim();
          const linkedUrl = calendarCoworkCallUrl({ description: paragraph });
          const textUrl = text.match(/^Join Cowork call:\s*(\S+)$/i)?.[1];
          const generated =
            text === 'Join Cowork call' ||
            (textUrl !== undefined && coworkCallUrl(textUrl) === linkedUrl);
          return generated && linkedUrl ? '' : paragraph;
        }
      )
      .trim(),
    location: coworkCallUrl(location.trim()) === existingUrl ? '' : location,
  };
}

/** The location event details show: empty when it is only the meeting's Cowork call link. */
export function calendarEventLocation(event: CalendarCallContent) {
  return removeCalendarCoworkCall(
    { location: event.location },
    calendarCoworkCallUrl(event)
  ).location.trim();
}

/** Attach one invitation link without replacing a physical location or notes. */
export function attachCalendarCoworkCall(
  content: Pick<CalendarCallContent, 'description' | 'location'>,
  url: string,
  existingUrl?: string
) {
  const clean = removeCalendarCoworkCall(content, existingUrl ?? url);
  return {
    description: `${clean.description}${clean.description ? '\n' : ''}<p>Join Cowork call: <a href="${url}">${url}</a></p>`,
    location: clean.location.trim() ? clean.location : url,
  };
}
