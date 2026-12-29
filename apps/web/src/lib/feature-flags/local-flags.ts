import type { FlagKey } from './declared';
import type { FeatureFlagSource } from './source';

/**
 * The features this app has. Upstream decides them per user on its servers; here they are a
 * fixed list. Everything not named is off: AI, billing, hosted integrations, email, calendar
 * sync, CRM, tours and promotions, and what this app has no backend for: databases, task
 * projects, time tracking, activity feeds, version history, templates, custom task statuses, and
 * Word and PowerPoint editing.
 */
const ON: ReadonlySet<FlagKey> = new Set<FlagKey>([
  // The normalized cache is a second database in the page; the server is on this computer.
  'disable-browser-turso-cache',
  'enable-calls',
  'enable-quick-calls',
  'enable-spreadsheets',
  'enable-psd-editor',
  'enable-fig-viewer',
  'enable-ai-editor', // Adobe Illustrator files, not artificial intelligence
  'enable-slides',
  'enable-snippets',
  'enable-tags-fe',
  'enable-tags-search-fe',
  'enable-tag-team-sharing',
  'enable-task-columns',
  'enable-task-tree',
  'enable-task-start-date',
  'enable-task-source-property',
  'enable-gantt',
  'enable-whole-day-dates',
  'enable-drive-redesign',
  'enable-new-inbox-view',
  'enable-new-app-views',
  'enable-inbox-notified-sort',
  'enable-recent-view',
  'enable-unified-notifications',
  'enable-entity-appearance',
  'enable-search-operators',
  'enable-home-view',
  'enable-channel-notification-gutter',
  'enable-channel-threads-preview',
  'enable-chat-sidebar-sections',
  'enable-notification-settings',
]);

export function createLocalFlagSource(): FeatureFlagSource {
  const read = (key: FlagKey) => ON.has(key);
  return {
    read,
    peek: read,
    payload: () => undefined,
    loaded: () => true,
    unreachable: () => false,
    subscribe: () => () => {},
  };
}
