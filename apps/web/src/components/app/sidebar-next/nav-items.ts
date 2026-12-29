import { LIST_VIEW_PATHS } from '@app/constants/list-views';
import { t } from '@app/lib/i18n';
import type { SidebarItem } from '@components/app/app-sidebar/sidebar';
import { TOKENS } from '@core/hotkey/tokens';
import BellFillIcon from '@icon/system/fill/bell-fill.svg';
import ChatsCircleFillIcon from '@icon/system/fill/chats-circle-fill.svg';
import FolderSimpleFillIcon from '@icon/system/fill/folder-simple-fill.svg';
import HouseFillIcon from '@icon/system/fill/house-fill.svg';
import ListChecksFillIcon from '@icon/system/fill/list-checks-fill.svg';
import PhoneCallFillIcon from '@icon/system/fill/phone-call-fill.svg';
import BellIcon from '@icon/system/regular/bell.svg';
import ChatsCircleIcon from '@icon/system/regular/chats-circle.svg';
import FolderSimpleIcon from '@icon/system/regular/folder-simple.svg';
import HouseIcon from '@icon/system/regular/house.svg';
import ListChecksIcon from '@icon/system/regular/list-checks.svg';
import PhoneCallIcon from '@icon/system/regular/phone-call.svg';
import PulseIcon from '@icon/system/regular/pulse.svg';
import PulseFillIcon from '@phosphor-fill/pulse-fill.svg';
import type { NavIcon } from './nav-glyph';
import type { SidebarPrefs } from './use-sidebar-prefs';

/**
 * A SidebarRail nav button's definition: a `SidebarItem` plus the filled icon
 * the button switches to while its view is active. Both are required here,
 * unlike `SidebarItem['icon']` — a rail button is nothing but its glyph.
 */
export type SidebarNextNavItem = Omit<SidebarItem, 'hotkeyToken'> & {
  /** Only destinations with a registered GoTo shortcut expose a key hint. */
  hotkeyToken?: SidebarItem['hotkeyToken'];
  icon: NavIcon;
  /** Matching active variant of `icon`, shown while the view is active. */
  iconActive: NavIcon;
};

/** More-menu destinations do not require an active icon or keyboard shortcut. */
export type SidebarNextMenuItem = Omit<
  SidebarNextNavItem,
  'iconActive' | 'hotkeyToken'
>;

/**
 * SidebarRail's nav buttons, in default render order.
 *
 * Original Cowork icons inherit `currentColor`, so the active button's `text-ink-muted` colours
 * the glyph.
 *
 * Every destination is an existing view id, so the `hotkeyToken`s are the ones
 * `GoToHotkeys` registers off `buildSidebarLinks` — `g h` reaches Home, `g f`
 * reaches Drive. These tokens only label the tooltips.
 */
export const SIDEBAR_NEXT_NAV_ITEMS = [
  {
    id: 'home',
    get label() {
      return t('nav.home');
    },
    href: LIST_VIEW_PATHS.home,
    icon: HouseIcon,
    iconActive: HouseFillIcon,
    hotkey: 'h',
    hotkeyToken: TOKENS.sidebar.goTo.home,
  },
  {
    id: 'notifications',
    get label() {
      return t('nav.notifications');
    },
    href: '/notifications',
    icon: BellIcon,
    iconActive: BellFillIcon,
    hotkey: 'i',
    hotkeyToken: TOKENS.sidebar.goTo.notifications,
  },
  {
    id: 'documents',
    get label() {
      return t('nav.drive');
    },
    href: LIST_VIEW_PATHS.documents,
    icon: FolderSimpleIcon,
    iconActive: FolderSimpleFillIcon,
    hotkey: 'f',
    hotkeyToken: TOKENS.sidebar.goTo.documents,
  },
  {
    id: 'channels',
    get label() {
      return t('nav.chat');
    },
    href: LIST_VIEW_PATHS.channels,
    icon: ChatsCircleIcon,
    iconActive: ChatsCircleFillIcon,
    hotkey: 'c',
    hotkeyToken: TOKENS.sidebar.goTo.channels,
  },
  {
    id: 'tasks',
    get label() {
      return t('nav.tasks');
    },
    href: LIST_VIEW_PATHS.tasks,
    icon: ListChecksIcon,
    iconActive: ListChecksFillIcon,
    hotkey: 't',
    hotkeyToken: TOKENS.sidebar.goTo.tasks,
  },
  {
    id: 'calls',
    get label() {
      return t('nav.calls');
    },
    href: LIST_VIEW_PATHS.calls,
    icon: PhoneCallIcon,
    iconActive: PhoneCallFillIcon,
    hotkey: 'l',
    hotkeyToken: TOKENS.sidebar.goTo.calls,
  },
  {
    id: 'activity',
    label: 'Activity',
    href: '/activity',
    icon: PulseIcon,
    iconActive: PulseFillIcon,
    hotkey: 'y',
    hotkeyToken: TOKENS.sidebar.goTo.activity,
  },
] satisfies SidebarNextNavItem[];

/** Availability gates for sidebar destinations. */
export type NavItemGates = {
  showForYou: boolean;
  showCustomers: boolean;
  showCalls: boolean;
  showReviews: boolean;
  showActivity: boolean;
  showExternal: boolean;
  showPasswords: boolean;
  /** User preferences for which items are shown and in what order. */
  prefs: SidebarPrefs;
};

/** Whether a feature-gated item is available for this account. */
export const isNavItemAvailable = (
  item: SidebarNextNavItem,
  gates: NavItemGates
): boolean => {
  if (item.id === 'for-you') return gates.showForYou;
  if (item.id === 'companies') return gates.showCustomers;
  if (item.id === 'calls') return gates.showCalls;
  if (item.id === 'reviews') return gates.showReviews;
  if (item.id === 'activity') return gates.showActivity;
  if (item.id === 'passwords') return gates.showPasswords;
  if (item.id === 'external') return gates.showExternal;
  return true;
};

/**
 * Passwords joined the rail after people saved custom orders. A saved order
 * without it places it right after Calendar, its default slot, instead of last;
 * every other id keeps the user's order.
 */
const withPasswords = (order: readonly string[]): readonly string[] => {
  if (order.includes('passwords')) return order;
  const calendar = order.indexOf('calendar');
  if (calendar === -1) return order;
  return [
    ...order.slice(0, calendar + 1),
    'passwords',
    ...order.slice(calendar + 1),
  ];
};

/**
 * Apply the user's custom order. Ids absent from `order` keep their relative
 * catalog position after ordered ones. Orders saved before Home could move
 * do not list it, and keep it first.
 */
export const orderNavItems = (
  items: SidebarNextNavItem[],
  order: readonly string[]
): SidebarNextNavItem[] => {
  if (order.length === 0) return items;

  const byId = new Map(items.map((item) => [item.id, item]));
  const used = new Set<string>();
  const result: SidebarNextNavItem[] = [];
  const push = (id: string) => {
    const item = byId.get(id);
    if (!item || used.has(id)) return;
    result.push(item);
    used.add(id);
  };

  const ids = order.includes('home') ? order : ['home', ...order];
  for (const id of withPasswords(ids)) {
    push(id);
    // For you sits under Home until the person gives it a place of its own.
    if (id === 'home' && !order.includes('for-you')) push('for-you');
  }

  for (const item of items) {
    if (!used.has(item.id)) result.push(item);
  }

  return result;
};

/** Available items in customize-menu order — includes both shown and hidden. */
export const customizableNavItems = (
  gates: NavItemGates
): SidebarNextNavItem[] =>
  orderNavItems(
    SIDEBAR_NEXT_NAV_ITEMS.filter((item) => isNavItemAvailable(item, gates)),
    gates.prefs.order
  );

/** Hidden rail items, available for quick open in the More menu. */
export const moreMenuItems = (gates: NavItemGates): SidebarNextMenuItem[] =>
  customizableNavItems(gates).filter((item) => gates.prefs.hidden.has(item.id));

/**
 * The nav buttons currently on the outer rail.
 *
 * Gates are passed in rather than read here: they are PostHog-backed, and
 * `isFeatureEnabled` does not track them, so a flag that resolves after mount
 * would never reach the rendered list. Callers subscribe with `useFeatureFlag`.
 */
export const visibleNavItems = (gates: NavItemGates): SidebarNextNavItem[] =>
  customizableNavItems(gates).filter(
    (item) => !gates.prefs.hidden.has(item.id)
  );

export const HOME_NAV_ITEM: SidebarNextNavItem = SIDEBAR_NEXT_NAV_ITEMS[0];

/**
 * The default page, where the app opens: the first item on the rail, or Home
 * when every item is hidden.
 */
export const defaultNavItem = (gates: NavItemGates): SidebarNextNavItem =>
  visibleNavItems(gates)[0] ?? HOME_NAV_ITEM;
