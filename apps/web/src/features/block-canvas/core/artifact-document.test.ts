import { describe, expect, it } from 'vitest';
import {
  ARTIFACT_CSP,
  composeArtifactDocument,
  isArtifactLoadMarker,
  usesArtifactLibrary,
} from './artifact-document';

const NO_LIBRARY = { styles: {}, components: {} };

const parse = (html: string) =>
  new DOMParser().parseFromString(html, 'text/html');

describe('composeArtifactDocument', () => {
  it('parses the content security policy before anything in the artifact', () => {
    const composed = composeArtifactDocument(
      '<html><head><script>run()</script></head><body>Hi</body></html>',
      {},
      NO_LIBRARY,
      'token'
    );

    const first = parse(composed).head.firstElementChild;
    expect(first?.getAttribute('http-equiv')).toBe('Content-Security-Policy');
    expect(first?.getAttribute('content')).toBe(ARTIFACT_CSP);
    expect(composed.indexOf('Content-Security-Policy')).toBeLessThan(
      composed.indexOf('<script>')
    );
  });

  it('keeps the policy first for a fragment with no head', () => {
    const composed = composeArtifactDocument(
      '<script>run()</script>',
      {},
      NO_LIBRARY,
      'token'
    );

    expect(parse(composed).head.firstElementChild?.tagName).toBe('META');
  });

  it('disarms meta refresh in every kind, which would navigate out of the policy', () => {
    const refresh =
      '<meta http-equiv="REFRESH" content="0;url=https://example.com">';
    for (const source of [
      `${refresh}<p>Hi</p>`,
      `<section>${refresh}<h1>Hi</h1></section>`,
      `<body><x-dc>${refresh}<p>Hi</p></x-dc></body>`,
    ]) {
      const composed = composeArtifactDocument(source, {}, NO_LIBRARY, 'token');

      expect(composed).toContain('Hi');
      expect(composed).not.toMatch(/http-equiv="refresh"/i);
    }
  });

  it('marks where each element sits in its source only while it is edited', () => {
    const at = (composed: string, selector: string) =>
      parse(composed).querySelector(selector)?.getAttribute('data-cowork-at');
    const slide =
      '<section><h1>Title</h1><div><p>One</p><img alt=""></div></section>';
    const page =
      '<html><body><h1>Title</h1><div><p>One</p></div></body></html>';
    const editing = { editToken: 'edit' };

    const slideEdited = composeArtifactDocument(
      slide,
      {},
      NO_LIBRARY,
      'token',
      editing
    );
    expect(at(slideEdited, 'h1')).toBe('0');
    expect(at(slideEdited, 'img')).toBe('1.1');
    expect(at(slideEdited, 'section')).toBeNull();
    expect(
      at(composeArtifactDocument(page, {}, NO_LIBRARY, 'token', editing), 'p')
    ).toBe('1.0');

    expect(
      composeArtifactDocument(slide, {}, NO_LIBRARY, 'token')
    ).not.toContain('data-cowork-at');
    expect(
      composeArtifactDocument(page, {}, NO_LIBRARY, 'token')
    ).not.toContain('data-cowork-at');
  });

  it('names each component template as the runtime mounts it, quotes and all', () => {
    const name = 'A"B&';
    const composed = composeArtifactDocument(
      `<html><head><meta name="dc-file" content="Root"></head><body><x-dc><dc-import name='A"B&amp;'></dc-import></x-dc></body></html>`,
      {},
      NO_LIBRARY,
      'token',
      {
        component: (wanted) =>
          wanted === name
            ? '<html><body><x-dc><p>Part</p></x-dc></body></html>'
            : undefined,
      }
    );

    const names = Array.from(
      parse(composed).querySelectorAll('template[data-dc-template]'),
      (template) => template.getAttribute('data-dc-template')
    );
    expect(names).toContain(name);
  });

  it('tells a page built from shared components from one that is not', () => {
    expect(
      usesArtifactLibrary('<cowork-component name="card"></cowork-component>')
    ).toBe(true);
    expect(usesArtifactLibrary('<cowork-style name="brand">')).toBe(true);
    expect(usesArtifactLibrary('<p>cowork-component</p>')).toBe(false);
  });

  it('exposes theme tokens as CSS variables', () => {
    const composed = composeArtifactDocument(
      '<p>Hi</p>',
      { '--color-ink': '#111' },
      NO_LIBRARY,
      'token'
    );

    expect(composed).toContain(':root{--color-ink:#111}');
  });

  it('expands components around their children, including nested ones', () => {
    const composed = composeArtifactDocument(
      '<cowork-component name="card"><cowork-component name="title">Hi</cowork-component></cowork-component>',
      {},
      {
        styles: {},
        components: {
          card: '<section class="card"><slot></slot></section>',
          title: '<h1><slot></slot></h1>',
        },
      },
      'token'
    );

    expect(parse(composed).body.innerHTML).toBe(
      '<section class="card"><h1>Hi</h1></section>'
    );
  });

  it('terminates on components that use each other', () => {
    const composed = composeArtifactDocument(
      '<cowork-component name="a"></cowork-component>',
      {},
      {
        styles: {},
        components: {
          a: '<cowork-component name="b"></cowork-component>',
          b: '<cowork-component name="a"></cowork-component>',
        },
      },
      'token'
    );

    expect(composed).not.toContain('cowork-component');
  });

  it('stops expanding a component that fans out past the budget', () => {
    const fanOut = '<cowork-component name="a"></cowork-component>'.repeat(20);
    const composed = composeArtifactDocument(
      '<cowork-component name="a"></cowork-component>',
      {},
      { styles: {}, components: { a: fanOut } },
      'token'
    );

    expect(composed).not.toContain('cowork-component');
  });

  it('adds shared styles and drops unknown names', () => {
    const composed = composeArtifactDocument(
      '<cowork-style name="brand"></cowork-style><cowork-style name="constructor"></cowork-style><cowork-component name="constructor">Kept</cowork-component>',
      {},
      { styles: { brand: 'h1{color:red}' }, components: {} },
      'token'
    );

    expect(composed).toContain('<style>h1{color:red}</style>');
    expect(composed).not.toContain('cowork-style');
    expect(parse(composed).body.textContent).toContain('Kept');
  });

  it('marks its own load before any artifact script can run', () => {
    const composed = composeArtifactDocument(
      '<script>run()</script>',
      {},
      NO_LIBRARY,
      'secret'
    );

    expect(composed.indexOf('secret')).toBeLessThan(composed.indexOf('run()'));
    expect(
      isArtifactLoadMarker({ coworkArtifactLoaded: 'secret' }, 'secret')
    ).toBe(true);
    expect(
      isArtifactLoadMarker({ coworkArtifactLoaded: 'guess' }, 'secret')
    ).toBe(false);
  });
});
