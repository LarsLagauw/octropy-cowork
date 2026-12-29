import type { FlagKey } from './declared';
import { createLocalFlagSource } from './local-flags';

/**
 * Where feature flags come from: a fixed list in this app (`local-flags.ts`). `useFeatureFlag`,
 * `ShowFeatureFlag` and `isFeatureEnabled` read flags only through it.
 */
export type FeatureFlagSource = {
  /** The flag's value, or `undefined` while the source has no answer for it. */
  read(key: FlagKey): boolean | undefined;
  /**
   * `read` for a look that is not a use (devtools listing flags): PostHog
   * counts no exposure, so the user is not counted in the flag's experiment.
   */
  peek(key: FlagKey): boolean | undefined;
  /** The flag's PostHog payload; flagPig has none (on/off only). */
  payload(key: FlagKey): unknown;
  /**
   * Whether the source has answered, or given up (an unreachable source
   * counts as answered, every flag off). Until then a flag is loading, not off.
   */
  loaded(): boolean;
  /** Whether the last fetch got no answer at all (blocked, offline, down). */
  unreachable(): boolean;
  /**
   * Calls `listener` once each answer (failed or not) has been applied;
   * returns the unsubscribe.
   */
  subscribe(listener: () => void): () => void;
};

export type FeatureFlagSourceKind = 'posthog' | 'flagpig';

/** Upstream's devtools ask which kind of source can be overridden; this one cannot. */
export function configuredFlagSourceKind(): FeatureFlagSourceKind {
  return 'posthog';
}

let configuredSource: FeatureFlagSource | undefined;

/** The build's one feature-flag source, created on first read. */
export function featureFlagSource(): FeatureFlagSource {
  configuredSource ??= createLocalFlagSource();
  return configuredSource;
}
