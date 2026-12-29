import type { ListView } from '@app/constants/list-views';

/** Base URL for the public documentation site. */
export const DOCS_BASE = 'https://octropy.net/cowork';

/** The operators Mail's search reads, on the Search page. */
export const EMAIL_SEARCH_DOCS_URL = `${DOCS_BASE}/product/search#search-mail`;

/** The operators the Search view reads, on the Search page. */
export const SEARCH_OPERATORS_DOCS_URL = `${DOCS_BASE}/product/search#search-operators`;

/** How databases work, linked from an empty database table. */
export const DATABASES_DOCS_URL = `${DOCS_BASE}/product/databases`;

/** Task projects have their own collection rather than a legacy ListView. */
export const PROJECTS_DOCS_URL = `${DOCS_BASE}/product/projects`;

/**
 * Public documentation page for each list view. This app has no documentation site, so no view
 * links to one.
 */
export const LIST_VIEW_DOCS_URL: Partial<Record<ListView, string>> = {};
