import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { ResultAsync } from 'neverthrow';
import { invoke } from './invoke';

/**
 * Bridge to the bundled coworkd daemon (the local agent runtime) supervised by
 * the desktop app's main process. Desktop only: callers gate on
 * `isDesktopPlatform()` before touching anything here.
 */

export type CoworkdPhase =
  | 'stopped'
  | 'starting'
  | 'installing-adapter'
  | 'pairing'
  | 'running'
  | 'error';

/** The daemon snapshot the main process folds service events into. */
export type CoworkdStatus = {
  phase: CoworkdPhase;
  agentId: string | null;
  agentName: string | null;
  workspace: string | null;
  /** Open pairing code awaiting approval, `XXXX-XXXX`. */
  pairingCode: string | null;
  pairingExpiresAt: string | null;
  harnessId: string | null;
  lastError: string | null;
};

export type CoworkdSupport = {
  /** Whether this build bundles the daemon on this platform. */
  supported: boolean;
  /** Suggested workspace directory for a first-time setup. */
  defaultWorkspace: string | null;
};

/** One installed agent, as reported by `coworkd detect-agents`. */
export type CoworkdDetectedAgent = {
  /** Stable preset id accepted by {@link coworkdStart}, e.g. `claude-code`. */
  id: string;
  name: string;
  note: string | null;
  /** Whether selecting this agent downloads an ACP adapter first. */
  needs_install: boolean;
};

/** The service config's state, as reported by `coworkd inspect`. */
export type CoworkdInspection = {
  config_path: string;
  exists: boolean;
  paired: boolean;
  error?: string;
  harness_id?: string;
  agent_id?: string;
  agent_name?: string;
  workspace?: string;
  web_url?: string;
};

export type CoworkdStartOptions = {
  agent?: string;
  workspace?: string;
};

const UNSUPPORTED: CoworkdSupport = { supported: false, defaultWorkspace: null };

/**
 * Whether this build can run the bundled daemon. Never rejects: a desktop
 * build older than the `coworkd_*` commands (or any IPC failure) reads as
 * unsupported, so callers fall back to the standalone install steps.
 */
export async function coworkdSupport(): Promise<CoworkdSupport> {
  const result = await ResultAsync.fromPromise(
    invoke<CoworkdSupport>('coworkd_support'),
    (error) => error
  );
  if (result.isErr()) {
    console.warn(
      'coworkd_support unavailable; treating as unsupported',
      result.error
    );
    return UNSUPPORTED;
  }
  return result.value;
}

export async function coworkdDetectAgents(): Promise<CoworkdDetectedAgent[]> {
  const result = await invoke<{ agents: CoworkdDetectedAgent[] }>(
    'coworkd_detect_agents'
  );
  return result.agents;
}

export function coworkdInspect(): Promise<CoworkdInspection> {
  return invoke<CoworkdInspection>('coworkd_inspect');
}

export function coworkdStart(
  options: CoworkdStartOptions
): Promise<CoworkdStatus> {
  return invoke<CoworkdStatus>('coworkd_start', { options });
}

export function coworkdStop(): Promise<CoworkdStatus> {
  return invoke<CoworkdStatus>('coworkd_stop');
}

export function coworkdStatus(): Promise<CoworkdStatus> {
  return invoke<CoworkdStatus>('coworkd_status');
}

/** Subscribe to daemon snapshot changes; resolves to the unlisten function. */
export function onCoworkdStatus(
  callback: (status: CoworkdStatus) => void
): Promise<UnlistenFn> {
  return listen<CoworkdStatus>('coworkd-status', (event) =>
    callback(event.payload)
  );
}
