import { describe, expect, it } from 'vitest';
import {
  extractSearchSnippet,
  extractSearchTerms,
  highlightTermsInText,
  mergeAdjacentCoworkEmTags,
  parseSearchHighlightSegments,
  visibleLength,
  windowSearchMatch,
} from './searchHighlight';

describe('visibleLength', () => {
  it('counts visible characters excluding cowork_em tags', () => {
    expect(visibleLength('hello')).toBe(5);
    expect(visibleLength('<cowork_em>hello</cowork_em>')).toBe(5);
    expect(visibleLength('the <cowork_em>quick</cowork_em> brown')).toBe(15);
  });

  it('strips invisible unicode characters', () => {
    expect(visibleLength('hello\u200Bworld')).toBe(10);
    expect(visibleLength('\u200B\u200F')).toBe(0);
  });

  it('collapses whitespace and newlines', () => {
    expect(visibleLength('hello\n\n  world')).toBe(11);
  });
});

describe('extractSearchTerms', () => {
  it('extracts terms from cowork_em tags', () => {
    expect(
      extractSearchTerms(
        'The <cowork_em>quick</cowork_em> brown <cowork_em>fox</cowork_em>'
      )
    ).toEqual(['quick', 'fox']);
  });

  it('returns empty array when no tags', () => {
    expect(extractSearchTerms('no highlights here')).toEqual([]);
  });

  it('handles adjacent tags', () => {
    expect(
      extractSearchTerms(
        '<cowork_em>hello</cowork_em> <cowork_em>world</cowork_em>'
      )
    ).toEqual(['hello', 'world']);
  });

  it('trims whitespace inside tags', () => {
    expect(extractSearchTerms('<cowork_em> padded </cowork_em>')).toEqual([
      'padded',
    ]);
  });
});

describe('extractSearchSnippet', () => {
  it('removes cowork_em tags and normalizes whitespace', () => {
    expect(
      extractSearchSnippet('The <cowork_em>quick</cowork_em>\n  brown   fox')
    ).toBe('The quick brown fox');
  });

  it('returns plain text unchanged', () => {
    expect(extractSearchSnippet('hello world')).toBe('hello world');
  });

  it('handles empty string', () => {
    expect(extractSearchSnippet('')).toBe('');
  });
});

describe('mergeAdjacentCoworkEmTags', () => {
  it('merges adjacent tags separated by whitespace', () => {
    expect(
      mergeAdjacentCoworkEmTags(
        'The <cowork_em>quick</cowork_em> <cowork_em>brown</cowork_em> fox'
      )
    ).toBe('The <cowork_em>quick brown</cowork_em> fox');
  });

  it('does not merge tags separated by non-whitespace', () => {
    expect(
      mergeAdjacentCoworkEmTags(
        '<cowork_em>Hello</cowork_em>, <cowork_em>world</cowork_em>'
      )
    ).toBe('<cowork_em>Hello</cowork_em>, <cowork_em>world</cowork_em>');
  });

  it('merges multiple adjacent tags', () => {
    expect(
      mergeAdjacentCoworkEmTags(
        '<cowork_em>a</cowork_em> <cowork_em>b</cowork_em> <cowork_em>c</cowork_em>'
      )
    ).toBe('<cowork_em>a b c</cowork_em>');
  });

  it('returns text without tags unchanged', () => {
    expect(mergeAdjacentCoworkEmTags('no tags here')).toBe('no tags here');
  });
});

describe('highlightTermsInText', () => {
  it('wraps matching terms in cowork_em tags', () => {
    expect(highlightTermsInText('hello world', ['hello'])).toBe(
      '<cowork_em>hello</cowork_em> world'
    );
  });

  it('is case-insensitive', () => {
    expect(highlightTermsInText('Hello World', ['hello'])).toBe(
      '<cowork_em>Hello</cowork_em> World'
    );
  });

  it('highlights multiple terms', () => {
    expect(highlightTermsInText('the quick brown fox', ['quick', 'fox'])).toBe(
      'the <cowork_em>quick</cowork_em> brown <cowork_em>fox</cowork_em>'
    );
  });

  it('returns text unchanged when no terms', () => {
    expect(highlightTermsInText('hello', [])).toBe('hello');
  });

  it('escapes regex special characters in terms', () => {
    expect(highlightTermsInText('price is $10.00', ['$10.00'])).toBe(
      'price is <cowork_em>$10.00</cowork_em>'
    );
  });
});

describe('windowSearchMatch', () => {
  it('returns full text when highlight is near the start', () => {
    expect(windowSearchMatch('<cowork_em>hello</cowork_em> world', 50)).toBe(
      '<cowork_em>hello</cowork_em> world'
    );
  });

  it('trims front when highlight is far from start', () => {
    const longPrefix = 'a '.repeat(50);
    const text = `${longPrefix}<cowork_em>match</cowork_em> end`;
    const result = windowSearchMatch(text, 10);
    expect(result.length).toBeLessThan(text.length);
    expect(result).toContain('<cowork_em>match</cowork_em>');
  });

  it('trims end when text after highlight is long', () => {
    const longSuffix = ' b'.repeat(50);
    const text = `<cowork_em>match</cowork_em>${longSuffix}`;
    const result = windowSearchMatch(text, 10);
    expect(result.length).toBeLessThan(text.length);
    expect(result).toContain('<cowork_em>match</cowork_em>');
  });

  it('returns text as-is when no cowork_em tag present', () => {
    expect(windowSearchMatch('no highlight here', 20)).toBe(
      'no highlight here'
    );
  });

  it('donates unused front budget to back when highlight is at start', () => {
    const longSuffix = 'b '.repeat(40);
    const text = `<cowork_em>match</cowork_em> ${longSuffix}`;
    const result = windowSearchMatch(text, 10);
    expect(result).toContain('<cowork_em>match</cowork_em>');
    const visibleAfter = result
      .slice(result.lastIndexOf('</cowork_em>') + '</cowork_em>'.length)
      .trim().length;
    expect(visibleAfter).toBeGreaterThan(10);
    expect(visibleAfter).toBeLessThanOrEqual(20);
  });

  it('donates unused back budget to front when highlight is at end', () => {
    const longPrefix = 'a '.repeat(40);
    const text = `${longPrefix}<cowork_em>match</cowork_em>`;
    const result = windowSearchMatch(text, 10);
    expect(result).toContain('<cowork_em>match</cowork_em>');
    const visibleBefore = result
      .slice(0, result.indexOf('<cowork_em>'))
      .trim().length;
    expect(visibleBefore).toBeGreaterThan(10);
    expect(visibleBefore).toBeLessThanOrEqual(20);
  });
});

describe('parseSearchHighlightSegments', () => {
  it('parses mixed content into segments', () => {
    expect(
      parseSearchHighlightSegments(
        'The <cowork_em>quick</cowork_em> brown <cowork_em>fox</cowork_em>'
      )
    ).toEqual([
      { text: 'The ', highlight: false },
      { text: 'quick', highlight: true },
      { text: ' brown ', highlight: false },
      { text: 'fox', highlight: true },
    ]);
  });

  it('handles text with no highlights', () => {
    expect(parseSearchHighlightSegments('plain text')).toEqual([
      { text: 'plain text', highlight: false },
    ]);
  });

  it('handles fully highlighted text', () => {
    expect(parseSearchHighlightSegments('<cowork_em>all</cowork_em>')).toEqual([
      { text: 'all', highlight: true },
    ]);
  });

  it('handles empty string', () => {
    expect(parseSearchHighlightSegments('')).toEqual([]);
  });
});
