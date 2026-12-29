/**
 * Upstream reports usage to analytics services. This app reports nothing to anybody: the calls
 * stay in the views, and every one of them does nothing.
 */
import type { AppEventNames, AppEvents } from '@app/lib/analytics/app-events';
import type { GoogleConversionAction } from '@app/lib/analytics/googleConversions';
import { redactPrivatePageTokens } from '@core/util/telemetryUrl';
import type { Language } from '@service-auth/generated/schemas/language';
import type { Team } from '@service-auth/generated/schemas/team';
import { type CaptureOptions, PostHog } from 'posthog-js';

export type AnalyticsProvider = 'ga' | 'meta-pixel' | 'posthog';

type TrackFn = <E extends AppEventNames | (string & {})>(
  event: E,
  data?: E extends keyof AppEvents ? AppEvents[E] : Record<string, unknown>,
  providersToSendTo?: AnalyticsProvider[],
  options?: { posthog?: CaptureOptions }
) => void;

export type MetaStandardEvent = 'Lead' | 'PageView' | (string & {});

export type AnalyticsInterface = {
  /** Never initialised, so it sends nothing. */
  posthog: PostHog;
  initializeProviders: () => void;
  track: TrackFn;
  trackMeta: (
    event: MetaStandardEvent,
    data?: Record<string, unknown>,
    options?: { eventID?: string }
  ) => void;
  trackGoogleConversion: (
    action: GoogleConversionAction,
    data?: { value?: number; currency?: string; transaction_id?: string }
  ) => void;
  identify: (userID: string, info: Record<string, unknown>) => void;
  linkMobileCapturePerson: (
    userId: string,
    email: string | null | undefined
  ) => void;
  setPlanProperties: (licenseStatus: string | undefined) => void;
  setInterfaceLanguage: (language: Language) => void;
  setTeamGroup: (team: Pick<Team, 'id' | 'name' | 'enterprise'>) => void;
  clearTeamGroup: () => void;
  reset: () => void;
  pageView: (
    pageTitle: string,
    opts?: { path?: string; location?: string }
  ) => void;
};

/** Whether the page's URL holds a call or invite token. */
export function isPrivateCallPage() {
  const path = window.location.pathname + window.location.hash;
  return redactPrivatePageTokens(path) !== path;
}

const nothing = () => {};

export const analytics: AnalyticsInterface = {
  posthog: new PostHog(),
  initializeProviders: nothing,
  track: nothing,
  trackMeta: nothing,
  trackGoogleConversion: nothing,
  identify: nothing,
  linkMobileCapturePerson: nothing,
  setPlanProperties: nothing,
  setInterfaceLanguage: nothing,
  setTeamGroup: nothing,
  clearTeamGroup: nothing,
  reset: nothing,
  pageView: nothing,
};
