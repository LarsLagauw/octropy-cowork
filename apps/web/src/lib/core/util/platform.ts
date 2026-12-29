import { type as osType } from '@tauri-apps/plugin-os';

type CoworkPlatform = 'web' | 'desktop' | 'ios' | 'android';
type NativeMobilePlatform = Extract<CoworkPlatform, 'ios' | 'android'>;

let cached: CoworkPlatform | undefined;

function detectPlatform(): CoworkPlatform {
  if (!isTauri()) return 'web';
  const os = osType();
  if (os === 'ios') return 'ios';
  if (os === 'android') return 'android';
  return 'desktop';
}

export function getPlatform(): CoworkPlatform {
  if (cached === undefined) cached = detectPlatform();
  return cached;
}

export function isPlatform(target: CoworkPlatform | CoworkPlatform[]): boolean {
  const platform = getPlatform();
  return Array.isArray(target)
    ? target.includes(platform)
    : platform === target;
}

function isMobilePlatform(): boolean;
function isMobilePlatform(
  platform: CoworkPlatform
): platform is NativeMobilePlatform;
function isMobilePlatform(platform: CoworkPlatform = getPlatform()): boolean {
  return platform === 'ios' || platform === 'android';
}

/** Whether this is the desktop (Tauri) app on macOS/Windows/Linux. */
export function isDesktopPlatform(): boolean {
  return isPlatform('desktop');
}

/** Whether this is the desktop (Tauri) app on macOS, which has a Dock. */
export function isMacDesktopPlatform(): boolean {
  return isDesktopPlatform() && osType() === 'macos';
}

/**
 * Whether the macOS desktop app draws its 40px title bar over the page. This app's own window
 * says so before the page loads (`desktop/app/src/window.rs`); the rest of the page runs as on
 * the web.
 */
export function hasOverlayTitleBar(): boolean {
  if (typeof window !== 'undefined' && '__COWORK_OVERLAY_TITLE_BAR__' in window)
    return true;
  return isPlatform('desktop') && osType() === 'macos';
}

/**
 * Whether this build can show desktop window tabs; the flag still decides per
 * user. macOS draws the strip in its overlay title bar, Linux in a row under
 * the native one (`DesktopTabRow`).
 */
export function desktopTabsSupported(): boolean {
  if (!isPlatform('desktop')) return false;
  const os = osType();
  return os === 'macos' || os === 'linux';
}

export function getNativeMobilePlatform() {
  const platform = getPlatform();
  return isMobilePlatform(platform) ? platform : undefined;
}

export function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}
