import { analytics } from '@app/lib/analytics';
import { t } from '@app/lib/i18n';
import { toast } from '@core/component/Toast/Toast';
import { loadedChannel, useChannelDirectory } from '@core/context/channels';
import { useUserId } from '@core/context/user';
import type { BackgroundEffect } from '@core/media/background-effect';
import { fireAndForget } from '@core/util/fireAndForget';
import { holdAutomaticReload } from '@core/util/reloadForNewerBuild';
import type { Span } from '@cowork/observability';
import {
  fetchActiveCall,
  invalidateActiveCallQueries,
  requestCallToken,
  requestStartCallToken,
  resumeCallRecording,
  stopCallRecording,
  useLeaveCallMutation,
} from '@queries/call/call';
import { makePersisted } from '@solid-primitives/storage';
import {
  createContext,
  createSignal,
  onCleanup,
  type ParentProps,
  useContext,
} from 'solid-js';
import { createStore } from 'solid-js/store';
import { CallAudioSink } from './CallAudioSink';
import {
  type CallPrejoinTracks,
  type CallSessionController,
  createCallSessionController,
  stopPrejoinTracks,
} from './CallSessionController';
import { type CallLifecycleState, createCallLifecycle } from './call-lifecycle';
import { traceCallMedia } from './call-media-telemetry';
import { publishCallResolution } from './call-resolution';
import { createCallSoundPlayer } from './call-sound-player';
import { CallVolumeProvider } from './context/call-volume';
import { createLatestAsyncRequestQueue } from './latest-async-request-queue';
import {
  getLivekit,
  LK_CONNECTION_STATE,
  LK_ROOM_EVENT,
  LK_TRACK_SOURCE,
  loadLivekit,
} from './livekit-loader';
import type {
  AudioCaptureOptions,
  ConnectionState,
  LocalTrack,
  RemoteParticipant,
  Room,
  ScreenShareCaptureOptions,
} from './mesh';
import { isMicrophoneAccessError } from './microphone-access';
import { showMicrophoneBlockedToast } from './microphone-blocked-toast';
import { channelIdOfNativeCallKey } from './native-call-key';
import { bindNativeCallLifecycle } from './native-call-lifecycle';
import {
  type NativeCallConnectionState,
  useMaybeNativeCallState,
} from './native-call-state';
import { createCallMediaPermissions } from './primitives/call-media-permissions';
import { createCallPin } from './primitives/create-call-pin';
import { createCallRecording } from './primitives/create-call-recording';
import { createRecordingConsent } from './primitives/create-recording-consent';
import { ScreenShareError } from './screen-share-error';
import {
  isNativeCallEnabled,
  prepareNativeCallJoin,
  registerCallKitCallEndedHandler,
} from './use-callkit';
import { CallFullscreenProvider } from './views/call-fullscreen-host';

type LivekitJsCallController = ReturnType<
  typeof import('./LivekitJsCallController')['createLivekitJsCallController']
>;
type LivekitJsCallControllerOptions = Parameters<
  typeof import('./LivekitJsCallController')['createLivekitJsCallController']
>[0];

export type CallParticipantInfo = {
  identity: string;
  isSpeaking: boolean;
  isMuted: boolean;
  hasVideo: boolean;
};

export type MediaDeviceInfo = {
  deviceId: string;
  label: string;
  kind: MediaDeviceKind;
};

export type MicNoiseSuppressionMode = 'off' | 'browser';

type NativeAudioProcessingConstraints = MediaTrackConstraints & {
  voiceIsolation?: ConstrainBoolean;
};

type NativeAudioProcessingSettings = MediaTrackSettings & {
  autoGainControl?: boolean;
  echoCancellation?: boolean;
  noiseSuppression?: boolean;
  voiceIsolation?: boolean;
};

type NativeAudioProcessingSupportedConstraints =
  MediaTrackSupportedConstraints & {
    voiceIsolation?: boolean;
  };

type AudioDeviceSwitchRequest = {
  room: Room;
  deviceId: string;
};

function audioDeviceSwitchRequestsAreEqual(
  left: AudioDeviceSwitchRequest,
  right: AudioDeviceSwitchRequest
): boolean {
  return left.room === right.room && left.deviceId === right.deviceId;
}

function supportedNativeAudioProcessingConstraints(): NativeAudioProcessingSupportedConstraints | null {
  return (
    (navigator.mediaDevices?.getSupportedConstraints?.() as
      | NativeAudioProcessingSupportedConstraints
      | undefined) ?? null
  );
}

function supportsNativeAudioProcessingConstraint(
  name: keyof NativeAudioProcessingSupportedConstraints
): boolean {
  const supported = supportedNativeAudioProcessingConstraints();
  if (!supported) return name !== 'voiceIsolation';
  return supported[name] === true;
}

function normalizeNoiseSuppressionMode(
  value: unknown
): MicNoiseSuppressionMode {
  if (value === false || value === 'false' || value === 'off') return 'off';
  return 'browser';
}

function isNoiseSuppressionEnabled(mode: MicNoiseSuppressionMode): boolean {
  return mode !== 'off';
}

function microphoneCaptureOptions(
  mode: MicNoiseSuppressionMode,
  deviceId?: string | null
): AudioCaptureOptions {
  const useBrowserProcessing = mode === 'browser';
  const noiseSuppressionSupported =
    supportsNativeAudioProcessingConstraint('noiseSuppression');

  return {
    // AGC runs inside the capture pipeline (AEC → AGC → NS). AGC-off left
    // quiet mics at low SNR, and noise suppression then gated their speech.
    ...(supportsNativeAudioProcessingConstraint('autoGainControl')
      ? { autoGainControl: true }
      : {}),
    echoCancellation: true,
    ...(noiseSuppressionSupported
      ? { noiseSuppression: useBrowserProcessing }
      : {}),
    // Voice isolation is a second, platform-level suppression stage; running
    // it on top of noiseSuppression cascades filters and attenuates voice.
    // Use it only as the fallback when noiseSuppression is unsupported.
    ...(supportsNativeAudioProcessingConstraint('voiceIsolation')
      ? { voiceIsolation: useBrowserProcessing && !noiseSuppressionSupported }
      : {}),
    ...(deviceId ? { deviceId: { exact: deviceId } } : {}),
  };
}

function screenShareCaptureOptions(
  includeAudio: boolean
): ScreenShareCaptureOptions {
  if (!includeAudio) return { audio: false };
  return {
    // Shared audio is usually music or video, which voice processing mangles.
    audio: {
      echoCancellation: false,
      noiseSuppression: false,
      autoGainControl: false,
      // System audio otherwise includes the call itself, so everyone hears
      // themselves echoed back through the share.
      restrictOwnAudio: true,
    },
    // Chromium offers system audio only when asked (Windows, ChromeOS); other
    // platforms and browsers capture tab audio or none.
    systemAudio: 'include',
  };
}

function nativeAudioProcessingConstraints(
  mode: MicNoiseSuppressionMode
): NativeAudioProcessingConstraints {
  const useBrowserProcessing = mode === 'browser';
  const noiseSuppressionSupported =
    supportsNativeAudioProcessingConstraint('noiseSuppression');

  return {
    // applyConstraints() replaces the track's entire constraint set, so echo
    // cancellation must be restated here or every mode change silently drops
    // it back to unconstrained.
    echoCancellation: true,
    // AGC stays on in every mode — see microphoneCaptureOptions.
    ...(supportsNativeAudioProcessingConstraint('autoGainControl')
      ? { autoGainControl: true }
      : {}),
    ...(noiseSuppressionSupported
      ? { noiseSuppression: useBrowserProcessing }
      : {}),
    // See microphoneCaptureOptions: voiceIsolation is only the fallback when
    // noiseSuppression is unsupported, never a second stacked layer.
    ...(supportsNativeAudioProcessingConstraint('voiceIsolation')
      ? { voiceIsolation: useBrowserProcessing && !noiseSuppressionSupported }
      : {}),
  };
}

function getLocalMicTrack(r: Room): LocalTrack | undefined {
  return r.localParticipant.getTrackPublication(LK_TRACK_SOURCE.Microphone)
    ?.track as LocalTrack | undefined;
}

function isActiveCallConnectionState(state: ConnectionState): boolean {
  return (
    state === LK_CONNECTION_STATE.Connecting ||
    state === LK_CONNECTION_STATE.Connected ||
    state === LK_CONNECTION_STATE.Reconnecting ||
    state === LK_CONNECTION_STATE.SignalReconnecting
  );
}

function isLiveLocalTrack(
  track: LocalTrack | null | undefined
): track is LocalTrack {
  return track?.mediaStreamTrack?.readyState === 'live';
}

async function applyNativeAudioProcessingToMicTrack(
  r: Room,
  mode: MicNoiseSuppressionMode
) {
  const mediaStreamTrack = getLocalMicTrack(r)?.mediaStreamTrack;
  if (!mediaStreamTrack || mediaStreamTrack.readyState === 'ended') return;

  try {
    await mediaStreamTrack.applyConstraints(
      nativeAudioProcessingConstraints(mode)
    );
  } catch (e) {
    console.error('failed to update native mic audio processing', e);
  }
}

// Swift exposes a transient `disconnecting` state that livekit-client lacks.
const NATIVE_TO_LIVEKIT_STATE = {
  disconnected: LK_CONNECTION_STATE.Disconnected,
  connecting: LK_CONNECTION_STATE.Connecting,
  connected: LK_CONNECTION_STATE.Connected,
  reconnecting: LK_CONNECTION_STATE.Reconnecting,
  disconnecting: LK_CONNECTION_STATE.Disconnected,
} satisfies Record<NativeCallConnectionState, ConnectionState>;

type CallStoreState = {
  connectionState: ConnectionState;
  activeChannelId: string | null;
  activeCallId: string | null;
  remoteParticipants: Map<string, RemoteParticipant>;
  isAudioMuted: boolean;
  isVideoMuted: boolean;
  isScreenSharing: boolean;
  trackVersion: number;
  speakerVersion: number;
  audioInputDevices: MediaDeviceInfo[];
  audioOutputDevices: MediaDeviceInfo[];
  videoInputDevices: MediaDeviceInfo[];
  activeAudioInputDeviceId: string | null;
  activeAudioOutputDeviceId: string | null;
  activeVideoInputDeviceId: string | null;
  noiseSuppressionMode: MicNoiseSuppressionMode;
  optimisticJoinChannelId: string | null;
  joinError: string | null;
  /** Which channel block has the Call tab selected (synced from channel UI). */
  callPageChannelId: string | null;
  // Mirrors the active call's pending share-with-team toggle (applied as
  // canonical team sharing when the call is archived). Seeded from the call
  // record once it loads and kept in sync by the
  // `call_share_with_team_toggled` event and local toggles.
  isSharedWithTeam: boolean;
};

const initialState: CallStoreState = {
  connectionState: LK_CONNECTION_STATE.Disconnected,
  activeChannelId: null,
  activeCallId: null,
  remoteParticipants: new Map(),
  isAudioMuted: false,
  isVideoMuted: true,
  isScreenSharing: false,
  trackVersion: 0,
  speakerVersion: 0,
  audioInputDevices: [],
  audioOutputDevices: [],
  videoInputDevices: [],
  activeAudioInputDeviceId: null,
  activeAudioOutputDeviceId: null,
  activeVideoInputDeviceId: null,
  noiseSuppressionMode: 'off',
  optimisticJoinChannelId: null,
  joinError: null,
  callPageChannelId: null,
  isSharedWithTeam: false,
};

// Persisted across reloads — users with hardware noise cancellation (e.g.
// AirPods Pro, Bose) need to disable app/browser-side NS to avoid cascading
// filters that attenuate voice. The custom deserializer migrates older values.
const [persistedNoiseSuppressionMode, setPersistedNoiseSuppressionMode] =
  makePersisted(createSignal<MicNoiseSuppressionMode>('browser'), {
    name: 'call.noiseSuppression',
    deserialize(data) {
      try {
        return normalizeNoiseSuppressionMode(JSON.parse(data));
      } catch {
        return normalizeNoiseSuppressionMode(data);
      }
    },
  });

// Persisted across reloads. Off by default: shared tab or system audio is heard
// by everyone in the call, so including it is an explicit choice.
const [persistedShareScreenAudio, setPersistedShareScreenAudio] = makePersisted(
  createSignal(false),
  { name: 'call.shareScreenAudio' }
);

export type CallState = {
  /** Media connection owned by the meeting session; channel calls use callLifecycle. */
  meetingSession: Pick<
    CallSessionController,
    'connectWithToken' | 'disconnect'
  >;
  /** Shared join, leave, and recovery lifecycle, with a reactive snapshot. */
  callLifecycle: ReturnType<typeof createCallLifecycle>;
  /** The LiveKit Room instance, null when not in a call */
  room: () => Room | null;
  /** Current connection state */
  connectionState: () => ConnectionState;
  /** Whether the local user is currently in a call */
  isInCall: () => boolean;
  /** Channel ID of the active call */
  activeChannelId: () => string | null;
  /** Call ID of the active call (from CallTokenResponse) */
  activeCallId: () => string | null;
  /** Call-owned focus shared by the stage and mini-player. */
  pin: ReturnType<typeof createCallPin<RemoteParticipant>>;
  /** Remote participants in the call */
  remoteParticipants: () => Map<string, RemoteParticipant>;
  /** Incremented when track subscription/mute state changes */
  trackVersion: () => number;
  /** Whether the local participant is currently speaking */
  isLocalSpeaking: () => boolean;
  /** Whether a remote participant is currently speaking (reactive) */
  isParticipantSpeaking: (participant: RemoteParticipant) => boolean;
  /** Whether local audio is muted */
  isAudioMuted: () => boolean;
  /** Whether local video is muted */
  isVideoMuted: () => boolean;
  microphonePermission: () => PermissionState;
  cameraPermission: () => PermissionState;
  cancelMediaPermissionRecovery: (device: 'microphone' | 'camera') => void;
  /** Whether local screen share is active */
  isScreenSharing: () => boolean;
  /**
   * Whether this participant may publish into the current call: it doesn't
   * ask for recording consent, or they agreed.
   */
  hasRecordingConsent: () => boolean;
  /** Whether the recording notice is asking this participant for consent */
  recordingNoticeOpen: () => boolean;
  /** Agree to be recorded in this call and publish the chosen media */
  consentToRecording: () => Promise<void>;
  /** Available audio input devices (microphones) */
  audioInputDevices: () => MediaDeviceInfo[];
  /** Available audio output devices (speakers) */
  audioOutputDevices: () => MediaDeviceInfo[];
  /** Available video input devices (cameras) */
  videoInputDevices: () => MediaDeviceInfo[];
  /** Currently active audio input device ID */
  activeAudioInputDeviceId: () => string | null;
  /** Currently active audio output device ID */
  activeAudioOutputDeviceId: () => string | null;
  /** Currently active video input device ID */
  activeVideoInputDeviceId: () => string | null;
  /** Toggle local audio */
  toggleAudio: () => Promise<void>;
  /** Toggle local video */
  toggleVideo: () => Promise<void>;
  /** Toggle screen sharing */
  toggleScreenShare: () => Promise<void>;
  /** Whether the next screen share captures tab or system audio */
  shareScreenAudio: () => boolean;
  /** Choose whether the next screen share captures tab or system audio */
  setShareScreenAudio: (value: boolean) => void;
  /** Switch active audio input device */
  switchAudioInput: (deviceId: string) => Promise<void>;
  /** Switch active audio output device */
  switchAudioOutput: (deviceId: string) => Promise<void>;
  /** Switch active video input device */
  switchVideoInput: (deviceId: string) => Promise<void>;
  /** Active mic noise suppression mode: off or the webview's own */
  noiseSuppressionMode: () => MicNoiseSuppressionMode;
  /** Whether mic noise suppression is enabled */
  isNoiseSuppressed: () => boolean;
  /** Toggle mic noise suppression on/off */
  toggleNoiseSuppression: () => Promise<void>;
  /** Whether we're in the optimistic join window */
  isConnecting: () => boolean;
  /** Error message from a failed join attempt */
  joinError: () => string | null;
  /**
   * Which channel has the Call tab focused in a channel split. `null` when no
   * channel block reports the Call tab.
   */
  callPageChannelId: () => string | null;
  /**
   * Channel blocks call this when the tab strip changes.
   */
  syncCallPageTab: (channelId: string, isCallTab: boolean) => void;
  /**
   * True when the active call and call-page channel match.
   */
  isCallPage: () => boolean;
  /** Always none: see the provider. */
  backgroundEffect: () => BackgroundEffect;
  /** Does nothing: see the provider. */
  setBackgroundEffect: (effect: BackgroundEffect) => Promise<void>;
  /** Whether the active call is currently shared with the creator's team */
  isSharedWithTeam: () => boolean;
  /** Update the locally-cached team-sharing flag (after a record load, an edit, or a sync event) */
  setSharedWithTeam: (value: boolean) => void;
  /** The active call's recording, and its owner's stop and resume. */
  recording: CallRecordingState;
};

type CallRecordingState = Pick<
  ReturnType<typeof createCallRecording>,
  | 'status'
  | 'pending'
  | 'canStop'
  | 'stop'
  | 'markStopped'
  | 'canResume'
  | 'resume'
  | 'markResumed'
>;

const CallContext = createContext<CallState>();

export function useCallContext(): CallState {
  const ctx = useContext(CallContext);
  if (!ctx) {
    throw new Error('useCallContext must be used within <CallProvider />');
  }
  return ctx;
}

export function useCallContextOptional(): CallState | undefined {
  return useContext(CallContext);
}

/**
 * Primitive that manages the LiveKit room lifecycle, event listeners,
 * and all readonly call state. Returns reactive state + mutation actions.
 */
function createCallState() {
  const channelDirectory = useChannelDirectory();
  const userId = useUserId();
  const leaveMutation = useLeaveCallMutation();
  const nativeCall = useMaybeNativeCallState();
  const recordingConsent = createRecordingConsent();
  const mediaPermissions = createCallMediaPermissions({
    onGranted: (device) =>
      device === 'microphone' ? toggleAudio(true) : toggleVideo(true),
  });
  const [room, setRoom] = createSignal<Room | null>(null);
  const [store, setStore] = createStore<CallStoreState>({
    ...initialState,
    noiseSuppressionMode: persistedNoiseSuppressionMode(),
  });
  // Native call builds play no join/leave cues and own the audio session;
  // browser calls are active from the Join tap (the optimistic join) until
  // they disconnect.
  const playCallSound = createCallSoundPlayer(
    userId,
    () =>
      !isNativeCallEnabled() &&
      (store.optimisticJoinChannelId !== null ||
        isActiveCallConnectionState(store.connectionState)),
    () => store.activeAudioOutputDeviceId
  );
  let mediaSetupVersion = 0;

  function nextMediaSetupVersion() {
    mediaSetupVersion += 1;
    return mediaSetupVersion;
  }

  function cancelPendingMediaSetup() {
    mediaSetupVersion += 1;
  }

  function isCurrentMediaSetup(targetRoom: Room, setupVersion: number) {
    return room() === targetRoom && mediaSetupVersion === setupVersion;
  }

  const hasRecordingConsent = () =>
    recordingConsent.hasConsent(store.activeCallId);

  /**
   * Every attempt to publish media (buttons, hotkeys, push-to-talk, permission
   * recovery) passes here first: before this call's consent it shows the
   * recording notice instead, and the caller publishes nothing.
   */
  function blockedByRecordingConsent(device?: 'microphone' | 'camera') {
    if (hasRecordingConsent()) return false;
    const callId = store.activeCallId;
    if (callId) recordingConsent.attempted(callId, device);
    return true;
  }

  const currentNativeCallSnapshot = () => nativeCall?.snapshot() ?? null;

  function currentMicrophoneCaptureOptions(
    deviceId?: string | null
  ): AudioCaptureOptions {
    return microphoneCaptureOptions(persistedNoiseSuppressionMode(), deviceId);
  }

  function logMicAudioProcessing(
    event: string,
    r: Room,
    extra?: Record<string, unknown>
  ) {
    const micTrack = getLocalMicTrack(r);
    const mediaStreamTrack = micTrack?.mediaStreamTrack;
    const settings = mediaStreamTrack?.getSettings() as
      | NativeAudioProcessingSettings
      | undefined;
    const constraints = mediaStreamTrack?.getConstraints() as
      | NativeAudioProcessingConstraints
      | undefined;

    // A requested constraint the engine reports back differently in settings
    // means the processing state was never actually applied (live-track
    // applyConstraints is not honored everywhere) — the key signal behind
    // "toggled noise suppression and nothing changed" reports.
    const constraintMismatch = (
      ['autoGainControl', 'echoCancellation', 'noiseSuppression'] as const
    ).some((name) => {
      const requested = constraints?.[name];
      return (
        typeof requested === 'boolean' &&
        settings?.[name] !== undefined &&
        settings[name] !== requested
      );
    });

    console.debug('[call] mic audio processing', {
      event,
      preferredMode: persistedNoiseSuppressionMode(),
      activeMode: store.noiseSuppressionMode,
      hasMicTrack: !!micTrack,
      micReadyState: mediaStreamTrack?.readyState,
      constraintMismatch,
      settings: {
        autoGainControl: settings?.autoGainControl,
        echoCancellation: settings?.echoCancellation,
        noiseSuppression: settings?.noiseSuppression,
        voiceIsolation: settings?.voiceIsolation,
        channelCount: settings?.channelCount,
        sampleRate: settings?.sampleRate,
      },
      constraints: {
        autoGainControl: constraints?.autoGainControl,
        echoCancellation: constraints?.echoCancellation,
        noiseSuppression: constraints?.noiseSuppression,
        voiceIsolation: constraints?.voiceIsolation,
      },
      ...extra,
    });

    analytics.track('call_audio_processing', {
      event,
      channelId: store.activeChannelId ?? '',
      callId: store.activeCallId ?? undefined,
      preferredMode: persistedNoiseSuppressionMode(),
      activeMode: store.noiseSuppressionMode,
      constraintMismatch,
      autoGainControl: settings?.autoGainControl,
      echoCancellation: settings?.echoCancellation,
      noiseSuppression: settings?.noiseSuppression,
      voiceIsolation: settings?.voiceIsolation,
      channelCount: settings?.channelCount,
      sampleRate: settings?.sampleRate,
      ...extra,
    });
  }

  // --- internal helpers ---

  // applyConstraints() calls can be reached concurrently (media setup, mute
  // toggle, device switch, NS toggle). They are serialized and each run re-reads
  // the persisted mode, so the latest choice wins.
  let micProcessingQueue: Promise<void> = Promise.resolve();

  /** Apply the preferred mic noise suppression mode to the current mic track. */
  function ensureNoiseSuppressionOnMicTrack(r: Room): Promise<void> {
    const run = micProcessingQueue.then(async () => {
      if (room() !== r) return;
      const mode = persistedNoiseSuppressionMode();
      if (mode !== 'off' && !isLiveLocalTrack(getLocalMicTrack(r))) return;
      setStore('noiseSuppressionMode', mode);
      await applyNativeAudioProcessingToMicTrack(r, mode);
      if (room() === r) logMicAudioProcessing(`noise-suppression-${mode}`, r);
    });
    micProcessingQueue = run.catch(() => {});
    return run;
  }

  function bumpTrackVersion() {
    setStore('trackVersion', (v) => v + 1);
  }

  function resetState() {
    // Preserve joinError across room teardown — LiveKit can emit Disconnected
    // when the network drops or reconnects; wiping joinError would hide the
    // "Try again" UI while the user is still not in the call (empty ChannelCallTab).
    setStore({
      ...initialState,
      joinError: store.joinError,
      noiseSuppressionMode: persistedNoiseSuppressionMode(),
    });
  }

  // --- device enumeration ---

  async function enumerateDevices() {
    const { Room } = getLivekit();

    try {
      const devices = await Room.getLocalDevices('audioinput');
      setStore(
        'audioInputDevices',
        devices.map((d) => ({
          deviceId: d.deviceId,
          label: d.label || `Microphone (${d.deviceId.slice(0, 5)})`,
          kind: d.kind,
        }))
      );
    } catch (e) {
      console.error('failed to enumerate audio input devices', e);
    }

    try {
      const devices = await Room.getLocalDevices('audiooutput');
      setStore(
        'audioOutputDevices',
        devices.map((d) => ({
          deviceId: d.deviceId,
          label: d.label || `Speaker (${d.deviceId.slice(0, 5)})`,
          kind: d.kind,
        }))
      );
    } catch (e) {
      console.error('failed to enumerate audio output devices', e);
    }

    try {
      const devices = await Room.getLocalDevices('videoinput');
      setStore(
        'videoInputDevices',
        devices.map((d) => ({
          deviceId: d.deviceId,
          label: d.label || `Camera (${d.deviceId.slice(0, 5)})`,
          kind: d.kind,
        }))
      );
    } catch (e) {
      console.error('failed to enumerate video input devices', e);
    }
  }

  function trackActiveDevices(r: Room) {
    const micPub = r.localParticipant.getTrackPublication(
      LK_TRACK_SOURCE.Microphone
    );
    if (micPub?.track) {
      const settings = (
        micPub.track as LocalTrack
      ).mediaStreamTrack?.getSettings();
      if (settings?.deviceId) {
        setStore('activeAudioInputDeviceId', settings.deviceId);
      }
    }

    // Audio output has no media track — use the room's active device or fall
    // back to the first enumerated output device so the radio is pre-selected.
    const activeOutput = r.getActiveDevice('audiooutput');
    const outputDevices = store.audioOutputDevices;
    if (
      activeOutput &&
      outputDevices.some((d) => d.deviceId === activeOutput)
    ) {
      setStore('activeAudioOutputDeviceId', activeOutput);
    } else if (outputDevices.length > 0) {
      setStore('activeAudioOutputDeviceId', outputDevices[0].deviceId);
    }

    // Only set the active video device when we can read it from a live track.
    // When video is off we leave it null — guessing would show the wrong
    // selection if the browser's default differs from the first enumerated device.
    const camPub = r.localParticipant.getTrackPublication(
      LK_TRACK_SOURCE.Camera
    );
    if (camPub?.track) {
      const settings = (
        camPub.track as LocalTrack
      ).mediaStreamTrack?.getSettings();
      if (settings?.deviceId) {
        setStore('activeVideoInputDeviceId', settings.deviceId);
      }
    }
  }

  function isCurrentLivekitRoom(targetRoom: Room): boolean {
    return (
      room() === targetRoom &&
      targetRoom.state !== LK_CONNECTION_STATE.Disconnected
    );
  }

  async function applyAudioInputSwitch({
    room: targetRoom,
    deviceId,
  }: AudioDeviceSwitchRequest): Promise<void> {
    if (!isCurrentLivekitRoom(targetRoom)) return;

    const activeDeviceId = targetRoom.getActiveDevice('audioinput');
    if (
      activeDeviceId === deviceId ||
      (!activeDeviceId && store.activeAudioInputDeviceId === deviceId)
    ) {
      return;
    }

    await targetRoom.switchActiveDevice('audioinput', deviceId);
    if (!isCurrentLivekitRoom(targetRoom)) return;

    setStore('activeAudioInputDeviceId', deviceId);

    const microphonePublication =
      targetRoom.localParticipant.getTrackPublication(
        LK_TRACK_SOURCE.Microphone
      );
    const microphoneTrack = microphonePublication?.track as
      | LocalTrack
      | undefined;
    if (
      !store.isAudioMuted &&
      !microphonePublication?.isMuted &&
      isLiveLocalTrack(microphoneTrack)
    ) {
      await ensureNoiseSuppressionOnMicTrack(targetRoom);
    }
  }

  async function applyAudioOutputSwitch({
    room: targetRoom,
    deviceId,
  }: AudioDeviceSwitchRequest): Promise<void> {
    if (!isCurrentLivekitRoom(targetRoom)) return;

    const activeDeviceId = targetRoom.getActiveDevice('audiooutput');
    if (
      activeDeviceId === deviceId ||
      (!activeDeviceId && store.activeAudioOutputDeviceId === deviceId)
    ) {
      return;
    }

    await targetRoom.switchActiveDevice('audiooutput', deviceId);
    if (!isCurrentLivekitRoom(targetRoom)) return;

    setStore('activeAudioOutputDeviceId', deviceId);
  }

  const enqueueAudioInputSwitch = createLatestAsyncRequestQueue(
    applyAudioInputSwitch,
    audioDeviceSwitchRequestsAreEqual
  );
  const enqueueAudioOutputSwitch = createLatestAsyncRequestQueue(
    applyAudioOutputSwitch,
    audioDeviceSwitchRequestsAreEqual
  );

  async function switchAudioInput(deviceId: string): Promise<void> {
    const targetRoom = room();
    if (!targetRoom) return;

    try {
      await enqueueAudioInputSwitch({ room: targetRoom, deviceId });
    } catch (e) {
      console.error('failed to switch audio input device', e);
    }
  }

  async function switchAudioOutput(deviceId: string): Promise<void> {
    const targetRoom = room();
    if (!targetRoom) return;

    try {
      await enqueueAudioOutputSwitch({ room: targetRoom, deviceId });
    } catch (e) {
      console.error('failed to switch audio output device', e);
    }
  }

  async function switchVideoInput(deviceId: string) {
    if (currentNativeCallSnapshot()) {
      console.info(
        '[callkit] ignoring JS video input switch; native drawer controls camera'
      );
      return;
    }

    const r = room();
    if (!r) return;
    try {
      await r.switchActiveDevice('videoinput', deviceId);
      setStore('activeVideoInputDeviceId', deviceId);

      // If camera is currently live, republish with the new device.
      if (!store.isVideoMuted) {
        await r.localParticipant.setCameraEnabled(false);
        await r.localParticipant.setCameraEnabled(true, {
          deviceId: { exact: deviceId },
        });
      }
    } catch (e) {
      console.error('failed to switch video input device', e);
    }
  }

  // Re-enumerate when devices change (e.g. headphones plugged in)
  const handleDeviceChange = () => {
    fireAndForget(enumerateDevices(), 'call-devices');
  };
  navigator.mediaDevices?.addEventListener('devicechange', handleDeviceChange);

  const currentConnectionState = () => {
    const native = currentNativeCallSnapshot();
    return native
      ? NATIVE_TO_LIVEKIT_STATE[native.connectionState]
      : store.connectionState;
  };

  const currentActiveChannelId = () => {
    const nativeKey =
      currentNativeCallSnapshot()?.channelId ??
      nativeCall?.bootstrapChannelId() ??
      null;
    // A native meeting is in a call but in no channel, like a browser one.
    if (nativeKey !== null) return channelIdOfNativeCallKey(nativeKey);
    return store.activeChannelId ?? store.optimisticJoinChannelId;
  };

  // iOS reports call ids as uppercase UUIDs; the server's are lowercase.
  const currentActiveCallId = () =>
    currentNativeCallSnapshot()?.callId.toLowerCase() ?? store.activeCallId;

  const currentIsAudioMuted = () =>
    currentNativeCallSnapshot()?.isAudioMuted ?? store.isAudioMuted;

  const currentIsVideoMuted = () =>
    currentNativeCallSnapshot()?.isVideoMuted ?? store.isVideoMuted;

  const currentIsInCall = () =>
    isActiveCallConnectionState(currentConnectionState()) ||
    (currentNativeCallSnapshot() === null &&
      (nativeCall?.bootstrapChannelId() ?? null) !== null) ||
    (currentNativeCallSnapshot() === null &&
      store.optimisticJoinChannelId !== null);

  const currentIsConnecting = () =>
    (currentNativeCallSnapshot() === null &&
      (nativeCall?.bootstrapChannelId() ?? null) !== null) ||
    (currentNativeCallSnapshot() === null &&
      store.optimisticJoinChannelId !== null) ||
    currentConnectionState() === LK_CONNECTION_STATE.Connecting ||
    currentConnectionState() === LK_CONNECTION_STATE.Reconnecting ||
    currentConnectionState() === LK_CONNECTION_STATE.SignalReconnecting;

  // --- mutations ---

  /** Publish a track the waiting room already captured. */
  async function publishPrejoinTrack(
    targetRoom: Room,
    source: keyof CallPrejoinTracks,
    mediaStreamTrack: MediaStreamTrack
  ) {
    await targetRoom.localParticipant.publishTrack(mediaStreamTrack, {
      source:
        LK_TRACK_SOURCE[source === 'microphone' ? 'Microphone' : 'Camera'],
    });
  }

  async function enableInitialCamera(targetRoom: Room) {
    const deviceId = store.activeVideoInputDeviceId;
    await targetRoom.localParticipant.setCameraEnabled(
      true,
      deviceId ? { deviceId: { exact: deviceId } } : undefined
    );
  }

  /** Reuse the prejoin track, falling back to device capture if it fails. */
  async function enablePrejoinOrDevice(
    targetRoom: Room,
    source: keyof CallPrejoinTracks,
    prejoinTrack: MediaStreamTrack | undefined,
    enableDevice: () => Promise<unknown>,
    mediaSpan?: Span
  ) {
    return mediaPermissions.capture(
      source,
      async () => {
        const callId = store.activeCallId;
        if (prejoinTrack?.readyState === 'live') {
          try {
            await traceCallMedia(
              'publish_prejoin',
              {
                'call.id': callId ?? undefined,
                'call.media.device': source,
              },
              () => publishPrejoinTrack(targetRoom, source, prejoinTrack),
              mediaSpan
            );
            return;
          } catch (e) {
            console.error(`failed to publish prejoin ${source} track`, e);
          }
        }
        prejoinTrack?.stop();
        await traceCallMedia(
          'enable',
          {
            'call.id': callId ?? undefined,
            'call.media.device': source,
          },
          enableDevice,
          mediaSpan
        );
      },
      () => room() === targetRoom
    );
  }

  async function finishLocalMediaSetup(
    targetRoom: Room,
    setupVersion: number,
    prejoinTracks?: CallPrejoinTracks,
    mediaSpan?: Span
  ) {
    // Each step claims its track; anything left unclaimed is stopped.
    const unclaimed = { ...prejoinTracks };
    const claim = (source: keyof CallPrejoinTracks) => {
      const track = unclaimed[source];
      delete unclaimed[source];
      return track;
    };
    try {
      await setUpLocalMedia(targetRoom, setupVersion, claim, mediaSpan);
    } finally {
      stopPrejoinTracks(unclaimed);
    }
  }

  /**
   * Finishes setup's microphone step: honor a mute that landed while it ran,
   * or finish the published track. Consent given during setup is left to
   * consentToRecording's own toggle, which owns the microphone then.
   */
  async function settleSetupMicrophone(
    targetRoom: Room,
    consentedDuringSetup: boolean
  ) {
    if (consentedDuringSetup) return;
    if (store.isAudioMuted || !hasRecordingConsent()) {
      // The user muted while the initial enable was in flight; honor their
      // latest intent instead of letting background setup re-open the mic.
      try {
        await targetRoom.localParticipant.setMicrophoneEnabled(false);
      } catch (e) {
        console.error('failed to keep microphone muted', e);
      }
      return;
    }
    await ensureNoiseSuppressionOnMicTrack(targetRoom);
  }

  async function setUpLocalMedia(
    targetRoom: Room,
    setupVersion: number,
    claim: (source: keyof CallPrejoinTracks) => MediaStreamTrack | undefined,
    mediaSpan?: Span
  ) {
    if (!isCurrentMediaSetup(targetRoom, setupVersion)) return;

    // Consent given while setup runs publishes the chosen media itself
    // (consentToRecording); setup then leaves those devices alone.
    const consentedAtStart = hasRecordingConsent();
    const consentedDuringSetup = () =>
      !consentedAtStart && hasRecordingConsent();

    // Respect the pre-join microphone preference before opening a device, and
    // publish nothing at all before this call's recording consent.
    try {
      if (store.isAudioMuted || !hasRecordingConsent()) {
        await targetRoom.localParticipant.setMicrophoneEnabled(false);
      } else {
        await enablePrejoinOrDevice(
          targetRoom,
          'microphone',
          claim('microphone'),
          () =>
            targetRoom.localParticipant.setMicrophoneEnabled(
              true,
              currentMicrophoneCaptureOptions(store.activeAudioInputDeviceId)
            ),
          mediaSpan
        );
      }
    } catch (e) {
      console.error('failed to enable microphone', e);
      if (isCurrentMediaSetup(targetRoom, setupVersion)) {
        setStore('isAudioMuted', true);
        if (isMicrophoneAccessError(e)) showMicrophoneBlockedToast('join');
      }
    }
    if (!isCurrentMediaSetup(targetRoom, setupVersion)) return;
    await settleSetupMicrophone(targetRoom, consentedDuringSetup());
    if (!isCurrentMediaSetup(targetRoom, setupVersion)) return;

    if (
      !store.isVideoMuted &&
      hasRecordingConsent() &&
      !consentedDuringSetup()
    ) {
      try {
        await enablePrejoinOrDevice(
          targetRoom,
          'camera',
          claim('camera'),
          () => enableInitialCamera(targetRoom),
          mediaSpan
        );
        if (!isCurrentMediaSetup(targetRoom, setupVersion)) return;
        if (store.isVideoMuted) {
          await targetRoom.localParticipant.setCameraEnabled(false);
        }
      } catch (error) {
        console.error('failed to enable camera', error);
        if (isCurrentMediaSetup(targetRoom, setupVersion))
          setStore('isVideoMuted', true);
      }
    }
    if (!isCurrentMediaSetup(targetRoom, setupVersion)) return;

    // Enumerate available devices and track active ones.
    await enumerateDevices();
    if (!isCurrentMediaSetup(targetRoom, setupVersion)) return;
    trackActiveDevices(targetRoom);
  }

  // Create the call controller on first use.
  let livekitJs: LivekitJsCallController | null = null;
  let livekitJsPromise: Promise<LivekitJsCallController> | null = null;
  let browserConnectGeneration = 0;
  let disposed = false;

  function getLivekitJsController(): Promise<LivekitJsCallController> {
    if (livekitJsPromise) return livekitJsPromise;

    livekitJsPromise = Promise.all([
      import('./LivekitJsCallController'),
      loadLivekit(),
    ])
      .then(([module]) => {
        if (disposed) {
          throw new Error('Call provider disposed while LiveKit was loading');
        }
        livekitJs = module.createLivekitJsCallController(livekitJsOptions);
        return livekitJs;
      })
      .catch((error: unknown) => {
        livekitJsPromise = null;
        throw error;
      });

    return livekitJsPromise;
  }

  const livekitJsOptions: LivekitJsCallControllerOptions = {
    room,
    setRoom,
    state: () => ({
      activeChannelId: store.activeChannelId,
      activeCallId: store.activeCallId,
      connectionState: store.connectionState,
    }),
    currentMicrophoneCaptureOptions,
    isActiveConnectionState: isActiveCallConnectionState,
    cancelPendingMediaSetup,
    nextMediaSetupVersion,
    finishLocalMediaSetup,
    resetState,
    setConnectionState: (state) => setStore('connectionState', state),
    setActiveCall: (channelId, callId) => {
      setStore('activeChannelId', channelId);
      setStore('activeCallId', callId);
    },
    setDuplicateConnectCallId: (callId) => {
      setStore('activeCallId', callId);
      setStore('optimisticJoinChannelId', null);
      setStore('joinError', null);
    },
    setInitialMediaState: (preferences) => {
      const defaults = {
        microphone: preferences?.microphoneEnabled !== false,
        camera: preferences?.cameraEnabled === true,
      };
      // In a call that asks for recording consent, the participant joins
      // with everything off and sees the notice until they join or
      // disconnect; joining then restores these defaults. Other calls apply
      // them now.
      const callId = store.activeCallId;
      const consented = callId !== null && recordingConsent.hasConsent(callId);
      if (callId && !consented) recordingConsent.joined(callId, defaults);
      setStore('isAudioMuted', !(consented && defaults.microphone));
      setStore('isVideoMuted', !(consented && defaults.camera));
      if (preferences?.microphoneDeviceId !== undefined)
        setStore(
          'activeAudioInputDeviceId',
          preferences.microphoneDeviceId || null
        );
      if (preferences?.cameraDeviceId !== undefined)
        setStore(
          'activeVideoInputDeviceId',
          preferences.cameraDeviceId || null
        );
      if (preferences?.speakerDeviceId !== undefined)
        setStore(
          'activeAudioOutputDeviceId',
          preferences.speakerDeviceId || null
        );
    },
    setRemoteParticipants: (participants) => {
      setStore('remoteParticipants', participants);
    },
    clearOptimisticJoin: () => {
      setStore('optimisticJoinChannelId', null);
      setStore('joinError', null);
    },
    bumpTrackVersion,
    bumpSpeakerVersion: () => setStore('speakerVersion', (v) => v + 1),
    setScreenSharing: (value) => setStore('isScreenSharing', value),
    playSound: playCallSound,
  };

  const mediaSession = createCallSessionController({
    nativeCall,
    jsConnect: async (tokenResponse, metadata) => {
      const generation = ++browserConnectGeneration;
      let handedOff = false;
      try {
        const controller = await getLivekitJsController();
        if (disposed || generation !== browserConnectGeneration) return;
        handedOff = true;
        return await controller.connect(tokenResponse, metadata);
      } finally {
        if (!handedOff) stopPrejoinTracks(metadata?.localTracks);
      }
    },
    jsDisconnect: async (disconnectOptions) => {
      // Cancel a connect that is still waiting on its dynamic import. This is
      // also reached by timeout/error recovery in the call lifecycle.
      browserConnectGeneration += 1;
      if (!livekitJsPromise) return;
      const controller = await getLivekitJsController();
      if (disposed) return;
      return controller.disconnect(disconnectOptions?.endNativeCall !== false);
    },
    clearOptimisticJoin: () => {
      setStore('optimisticJoinChannelId', null);
      setStore('joinError', null);
    },
  });

  async function toggleAudio(enabled?: boolean) {
    const r = room();
    if (!r) return;
    let newMuted = !store.isAudioMuted;
    if (enabled !== undefined) newMuted = !enabled;
    else if (mediaPermissions.microphone() === 'denied') newMuted = false;
    if (!newMuted && blockedByRecordingConsent('microphone')) return;
    try {
      if (newMuted) {
        mediaPermissions.cancelRecovery('microphone');
        await traceCallMedia(
          'toggle',
          {
            'call.id': store.activeCallId ?? undefined,
            'call.media.device': 'microphone',
            'call.media.enabled': false,
          },
          () => r.localParticipant.setMicrophoneEnabled(false)
        );
      } else {
        // Re-enable the mic. When the muted publication survived
        // (stopMicTrackOnMute is false) this only unmutes and the capture
        // options are ignored; they matter when the track was stopped and
        // must be recreated (e.g. after a device unplug).
        const deviceId = store.activeAudioInputDeviceId;
        await traceCallMedia(
          'toggle',
          {
            'call.id': store.activeCallId ?? undefined,
            'call.media.device': 'microphone',
            'call.media.enabled': true,
          },
          () =>
            mediaPermissions.capture(
              'microphone',
              () =>
                r.localParticipant.setMicrophoneEnabled(
                  true,
                  currentMicrophoneCaptureOptions(deviceId)
                ),
              () => room() === r,
              async () => {
                await r.localParticipant.setMicrophoneEnabled(false);
                newMuted = true;
              }
            )
        );
        // The mic track may have changed — re-apply the selected audio processing.
        await ensureNoiseSuppressionOnMicTrack(r);
      }
      if (room() === r) setStore('isAudioMuted', newMuted);
    } catch (e) {
      console.error('failed to toggle audio', e);
      if (isMicrophoneAccessError(e)) showMicrophoneBlockedToast('unmute');
      throw e;
    }
  }

  async function toggleVideo(enabled?: boolean) {
    if (currentNativeCallSnapshot()) {
      console.info(
        '[callkit] ignoring JS video toggle; native drawer controls camera'
      );
      return;
    }

    const r = room();
    if (!r) return;
    let newMuted = !store.isVideoMuted;
    if (enabled !== undefined) newMuted = !enabled;
    else if (mediaPermissions.camera() === 'denied') newMuted = false;
    if (!newMuted && blockedByRecordingConsent('camera')) return;
    try {
      if (newMuted) {
        mediaPermissions.cancelRecovery('camera');
        await traceCallMedia(
          'toggle',
          {
            'call.id': store.activeCallId ?? undefined,
            'call.media.device': 'camera',
            'call.media.enabled': false,
          },
          () => r.localParticipant.setCameraEnabled(false)
        );
      } else {
        const deviceId = store.activeVideoInputDeviceId;
        await traceCallMedia(
          'toggle',
          {
            'call.id': store.activeCallId ?? undefined,
            'call.media.device': 'camera',
            'call.media.enabled': true,
          },
          () =>
            mediaPermissions.capture(
              'camera',
              () =>
                r.localParticipant.setCameraEnabled(
                  true,
                  deviceId ? { deviceId: { exact: deviceId } } : undefined
                ),
              () => room() === r,
              async () => {
                await r.localParticipant.setCameraEnabled(false);
                newMuted = true;
              }
            )
        );
        // Read the actual device the browser chose so the dropdown is accurate
        const camPub = r.localParticipant.getTrackPublication(
          LK_TRACK_SOURCE.Camera
        );
        if (camPub?.track) {
          const settings = (
            camPub.track as LocalTrack
          ).mediaStreamTrack?.getSettings();
          if (settings?.deviceId) {
            setStore('activeVideoInputDeviceId', settings.deviceId);
          }
        }
      }
      if (room() === r) setStore('isVideoMuted', newMuted);
    } catch (e) {
      console.error('failed to toggle video', e);
      throw e;
    }
  }

  async function toggleScreenShare() {
    const r = room();
    if (!r) return;
    const newSharing = !store.isScreenSharing;
    if (newSharing && blockedByRecordingConsent()) return;
    try {
      const outcome = await traceCallMedia(
        'screen_share',
        {
          'call.id': store.activeCallId ?? undefined,
          'call.media.enabled': newSharing,
        },
        async (span) => {
          if (newSharing) {
            // The picker stays out of the startup bundle CallProvider is in.
            const { startScreenShare } = await import('./screen-share');
            return startScreenShare(
              r,
              span,
              screenShareCaptureOptions(persistedShareScreenAudio())
            );
          }
          await r.localParticipant.setScreenShareEnabled(false);
          return 'shared';
        }
      );
      if (outcome === 'cancelled') return;
      setStore('isScreenSharing', newSharing);
      analytics.track('call_action', {
        action: 'screen_share_toggled',
        channelId: store.activeChannelId ?? '',
        callId: store.activeCallId ?? undefined,
        enabled: newSharing,
        audio: newSharing ? persistedShareScreenAudio() : undefined,
      });
    } catch (e) {
      console.error('failed to toggle screen share', e);
      // The controls show it; browser picker failures include cancelling.
      if (e instanceof ScreenShareError) throw e;
    }
  }

  async function consentToRecording() {
    const callId = store.activeCallId;
    if (!callId) return;
    const media = recordingConsent.consent(callId);
    analytics.track('call_action', {
      action: 'recording_consented',
      channelId: store.activeChannelId ?? '',
      callId,
    });

    // Each device fails on its own (a blocked camera keeps the microphone);
    // the toggles already log and show their own failures.
    if (media.microphone) {
      try {
        await toggleAudio(true);
      } catch {
        // Reported by toggleAudio.
      }
    }
    if (media.camera) {
      try {
        await toggleVideo(true);
      } catch {
        // Reported by toggleVideo.
      }
    }
  }

  function setSharedWithTeam(value: boolean) {
    setStore('isSharedWithTeam', value);
  }

  async function toggleNoiseSuppression() {
    const newMode: MicNoiseSuppressionMode = isNoiseSuppressionEnabled(
      store.noiseSuppressionMode
    )
      ? 'off'
      : 'browser';

    setStore('noiseSuppressionMode', newMode);
    setPersistedNoiseSuppressionMode(newMode);

    const r = room();
    if (!r) return;

    try {
      await ensureNoiseSuppressionOnMicTrack(r);
    } catch (e) {
      console.error('failed to toggle noise suppression', e);
    }
  }

  // --- optimistic join ---

  function beginOptimisticJoin(channelId: string) {
    // Do not clear joinError here — retries should keep the error panel visible
    // with `isJoining` until LiveKit connects.
    setStore('optimisticJoinChannelId', channelId);
  }

  function rollbackOptimisticJoin() {
    setStore('optimisticJoinChannelId', null);
  }

  function setJoinError(error: string | null) {
    setStore('joinError', error);
  }

  function syncCallPageTab(channelId: string, isCallTab: boolean) {
    if (isCallTab) {
      setStore('callPageChannelId', channelId);
    } else if (store.callPageChannelId === channelId) {
      setStore('callPageChannelId', null);
    }
  }

  // Every surface (channel, meeting, native) joins through here, so what
  // each join answer says about the call's recording is known before any
  // media is set up.
  const joinWithRecording: CallSessionController['connectWithToken'] = (
    token,
    metadata
  ) => {
    recordingConsent.connecting(token);
    return mediaSession.connectWithToken(token, metadata);
  };
  /**
   * The owner resumed the recording: someone who never agreed in this call
   * takes down their microphone, camera and screen at once, before the
   * recorder joins, and sees the notice again; agreeing turns back on what
   * they had on.
   */
  function askConsentAgainOnResume(callId: string, consentRequired: boolean) {
    const media = {
      microphone: !store.isAudioMuted,
      camera: !store.isVideoMuted,
    };
    if (!recordingConsent.resumed(callId, consentRequired, media)) return;
    if (callId !== store.activeCallId) return;
    analytics.track('call_action', {
      action: 'recording_consent_asked_again',
      channelId: store.activeChannelId ?? '',
      callId,
    });
    fireAndForget(takeDownUnconsentedMedia(), 'call-recording-consent-again');
  }

  // Each device fails on its own; the toggles log their own failures.
  async function takeDownUnconsentedMedia() {
    const tasks: Promise<void>[] = [];
    if (!store.isAudioMuted) tasks.push(toggleAudio(false));
    if (!store.isVideoMuted) tasks.push(toggleVideo(false));
    if (store.isScreenSharing) tasks.push(toggleScreenShare());
    await Promise.allSettled(tasks);
  }

  // Whether the joined call is still recorded, kept current when its owner
  // stops or resumes it; a stop lifts the consent gate, since nothing is
  // recorded, and a resume puts it back for whoever never agreed.
  const callRecording = createCallRecording({
    connect: joinWithRecording,
    activeCallId: currentActiveCallId,
    room,
    stopCallRecording,
    resumeCallRecording,
    onStopped: recordingConsent.stopped,
    onResumed: askConsentAgainOnResume,
    onResumeFailed: () => toast.failure(t('calls.resumeRecordingFailed')),
  });
  const callSession: CallSessionController = {
    ...mediaSession,
    connectWithToken: callRecording.connectWithToken,
  };

  // When this client joined its current call, for time-in-call analytics.
  let joinedAt: number | undefined;
  const lifecycle = createCallLifecycle({
    shouldRequestToken: callSession.shouldRequestToken,
    prepareToken: prepareNativeCallJoin,
    requestToken: requestCallToken,
    startCall: requestStartCallToken,
    connect: (token, source) =>
      callSession.connectWithToken(token, {
        channelTitle: token.channelId
          ? (loadedChannel(channelDirectory.lookup(token.channelId))?.name ??
            null)
          : null,
        recovery: source === 'auto_rejoin' || source === 'restore',
      }),
    disconnect: callSession.disconnect,
    leave: (id) => leaveMutation.mutateAsync(id),
    lookup: fetchActiveCall,
    currentCall: () => {
      const channelId = currentActiveChannelId();
      return channelId
        ? { channelId, callId: currentActiveCallId() }
        : undefined;
    },
    beginJoin: beginOptimisticJoin,
    rollbackJoin: rollbackOptimisticJoin,
    setError: setJoinError,
    microphoneBlocked: () => showMicrophoneBlockedToast('join'),
    watch: (_call, disconnected, nativeEnded) => {
      // Capture the room: its own disconnect handler resets the store first.
      const currentRoom = room();
      currentRoom?.on(LK_ROOM_EVENT.Disconnected, disconnected);
      const unregister = registerCallKitCallEndedHandler(nativeEnded);
      return () => {
        currentRoom?.off(LK_ROOM_EVENT.Disconnected, disconnected);
        unregister();
      };
    },
    onJoined: (call, source) => {
      const answeringUserId = userId();
      if (answeringUserId && call.callId) {
        publishCallResolution({
          type: 'answered',
          callId: call.callId,
          answeredBy: answeringUserId,
        });
      }
      fireAndForget(invalidateActiveCallQueries(), 'call-membership');
      joinedAt = Date.now();
      analytics.track('call_action', {
        action: 'joined',
        channelId: call.channelId,
        callId: call.callId ?? undefined,
        trigger: source,
      });
    },
    onLeft: (call, reason) => {
      const secondsInCall =
        joinedAt === undefined
          ? undefined
          : Math.round((Date.now() - joinedAt) / 1000);
      joinedAt = undefined;
      analytics.track('call_action', {
        action: 'left',
        channelId: call.channelId,
        callId: call.callId ?? undefined,
        leaveReason: reason,
        secondsInCall,
      });
    },
    reportError: (error) => console.error('call lifecycle failed', error),
  });
  const [lifecycleSnapshot, setLifecycleSnapshot] = createSignal(
    lifecycle.getState()
  );
  // Reloading into a newer app build would cut the call off.
  let releaseReloadHold: (() => void) | undefined;
  const holdReloadDuringCall = (state: CallLifecycleState) => {
    const inCall = state.t !== 'idle' && state.t !== 'failed';
    if (inCall && !releaseReloadHold) {
      releaseReloadHold = holdAutomaticReload();
    } else if (!inCall && releaseReloadHold) {
      releaseReloadHold();
      releaseReloadHold = undefined;
    }
  };
  holdReloadDuringCall(lifecycle.getState());
  const unsubscribeLifecycle = lifecycle.subscribe((state) => {
    setLifecycleSnapshot(state);
    holdReloadDuringCall(state);
  });

  const unsubscribeNative =
    isNativeCallEnabled() && nativeCall
      ? bindNativeCallLifecycle(nativeCall, lifecycle)
      : undefined;

  // --- cleanup ---

  onCleanup(() => {
    unsubscribeNative?.();
    unsubscribeLifecycle();
    releaseReloadHold?.();
    lifecycle.dispose();
    disposed = true;
    browserConnectGeneration += 1;
    navigator.mediaDevices?.removeEventListener(
      'devicechange',
      handleDeviceChange
    );
    livekitJs?.dispose();
  });

  // --- public API ---

  const state: CallState = {
    meetingSession: {
      connectWithToken: callSession.connectWithToken,
      disconnect: callSession.disconnect,
    },
    callLifecycle: {
      ...lifecycle,
      getState: () => {
        lifecycleSnapshot();
        return lifecycle.getState();
      },
    },
    // readonly state
    room,
    connectionState: currentConnectionState,
    isInCall: currentIsInCall,
    activeChannelId: currentActiveChannelId,
    activeCallId: currentActiveCallId,
    pin: createCallPin({
      callId: currentActiveCallId,
      participants: () =>
        Array.from(store.remoteParticipants.values()).filter((p) => !p.isAgent),
      screens: () => {
        store.trackVersion;
        return Array.from(store.remoteParticipants.values()).filter((p) => {
          if (p.isAgent) return false;
          const publication = p.getTrackPublication(
            LK_TRACK_SOURCE.ScreenShare
          );
          return (
            !!publication?.track &&
            publication.isSubscribed &&
            !publication.isMuted
          );
        });
      },
      screenSharing: () => store.isScreenSharing,
    }),
    remoteParticipants: () => store.remoteParticipants,
    trackVersion: () => store.trackVersion,
    isLocalSpeaking: () => {
      store.speakerVersion;
      const identity = room()?.localParticipant.identity;
      return identity !== undefined && livekitJs?.isSpeaking(identity) === true;
    },
    isParticipantSpeaking: (participant: RemoteParticipant) => {
      store.speakerVersion;
      return livekitJs?.isSpeaking(participant.identity) === true;
    },
    isAudioMuted: currentIsAudioMuted,
    isVideoMuted: currentIsVideoMuted,
    microphonePermission: mediaPermissions.microphone,
    cameraPermission: mediaPermissions.camera,
    cancelMediaPermissionRecovery: mediaPermissions.cancelRecovery,
    isScreenSharing: () => store.isScreenSharing,
    hasRecordingConsent,
    recordingNoticeOpen: () =>
      room() !== null && recordingConsent.noticeOpen(store.activeCallId),
    consentToRecording,
    audioInputDevices: () => store.audioInputDevices,
    audioOutputDevices: () => store.audioOutputDevices,
    videoInputDevices: () => store.videoInputDevices,
    activeAudioInputDeviceId: () => store.activeAudioInputDeviceId,
    activeAudioOutputDeviceId: () => store.activeAudioOutputDeviceId,
    activeVideoInputDeviceId: () => store.activeVideoInputDeviceId,
    isConnecting: currentIsConnecting,

    // mutations
    toggleAudio,
    toggleVideo,
    toggleScreenShare,
    shareScreenAudio: persistedShareScreenAudio,
    setShareScreenAudio: (value) => setPersistedShareScreenAudio(value),
    switchAudioInput,
    switchAudioOutput,
    switchVideoInput,
    noiseSuppressionMode: () => store.noiseSuppressionMode,
    isNoiseSuppressed: () =>
      isNoiseSuppressionEnabled(store.noiseSuppressionMode),
    toggleNoiseSuppression,
    joinError: () => store.joinError,
    callPageChannelId: () => store.callPageChannelId,
    syncCallPageTab,
    isCallPage: () => {
      store.callPageChannelId;
      currentActiveChannelId();
      const page = store.callPageChannelId;
      const active = currentActiveChannelId();
      return page !== null && active !== null && page === active;
    },
    // Background effects need a model fetched from someone's server; macOS has
    // its own (the video menu in the menu bar, while the camera is on).
    backgroundEffect: () => ({ type: 'none' }) as const,
    setBackgroundEffect: async () => {},
    isSharedWithTeam: () => store.isSharedWithTeam,
    setSharedWithTeam,
    recording: {
      status: callRecording.status,
      pending: callRecording.pending,
      canStop: callRecording.canStop,
      stop: callRecording.stop,
      markStopped: callRecording.markStopped,
      canResume: callRecording.canResume,
      resume: callRecording.resume,
      markResumed: callRecording.markResumed,
    },
  };

  return state;
}

export function CallProvider(props: ParentProps) {
  const state = createCallState();

  return (
    <CallContext.Provider value={state}>
      <CallVolumeProvider>
        <CallFullscreenProvider callId={state.activeCallId}>
          {props.children}
        </CallFullscreenProvider>
      </CallVolumeProvider>
      <CallAudioSink />
    </CallContext.Provider>
  );
}
