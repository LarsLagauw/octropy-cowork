import { fireAndForget } from '@core/util/fireAndForget';
import { onCleanup } from 'solid-js';
import { createStore } from 'solid-js/store';
import type { CallState } from '../CallContext';

export type CallMediaControlsState = Pick<
  CallState,
  | 'isConnecting'
  | 'isAudioMuted'
  | 'isVideoMuted'
  | 'isScreenSharing'
  | 'toggleAudio'
  | 'toggleVideo'
  | 'toggleScreenShare'
  | 'shareScreenAudio'
  | 'setShareScreenAudio'
  | 'audioInputDevices'
  | 'audioOutputDevices'
  | 'videoInputDevices'
  | 'activeAudioInputDeviceId'
  | 'activeAudioOutputDeviceId'
  | 'activeVideoInputDeviceId'
  | 'switchAudioInput'
  | 'switchAudioOutput'
  | 'switchVideoInput'
  | 'isNoiseSuppressed'
  | 'toggleNoiseSuppression'
> &
  Partial<
    Pick<
      CallState,
      | 'microphonePermission'
      | 'cameraPermission'
      | 'cancelMediaPermissionRecovery'
    >
  >;

/** Runs a media control's action and keeps what went wrong for the bar. */
export function createCallMediaSettings() {
  const [state, setState] = createStore<{ error?: string }>({});
  const error = () => state.error;
  let disposed = false;
  onCleanup(() => {
    disposed = true;
  });

  async function run(action: () => void | Promise<void>): Promise<boolean> {
    setState('error', undefined);
    try {
      await action();
      return true;
    } catch (error) {
      if (!disposed)
        setState(
          'error',
          error instanceof Error
            ? error.message
            : 'Could not update call settings.'
        );
      return false;
    }
  }
  const fire = (action: () => void | Promise<void>) =>
    fireAndForget(run(action), 'channel-call');

  return { error, fire };
}
