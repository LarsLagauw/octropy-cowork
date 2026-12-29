/**
 * Upstream showed tutorial videos in these places. This app ships none, so the entries draw
 * nothing; the views that place them stay as they are upstream.
 */
export type TutorialId =
  | 'mail'
  | 'home'
  | 'chat'
  | 'tasks'
  | 'docs'
  | 'spreadsheets'
  | 'databases'
  | 'canvas'
  | 'drive'
  | 'crm'
  | 'calendar'
  | 'calls'
  | 'agents'
  | 'github'
  | 'scheduling'
  | 'whatsapp';

export type TutorialEntryWording = {
  label: () => string;
  description: (length: string) => string;
  dismiss?: () => string;
};

type EntryProps = {
  tutorial: TutorialId;
  class?: string;
  named?: boolean;
  wording?: TutorialEntryWording;
};

export const TutorialPill = (_props: EntryProps) => null;
export const TutorialRow = (_props: EntryProps) => null;
export const TutorialSidebarItem = (_props: EntryProps) => null;
