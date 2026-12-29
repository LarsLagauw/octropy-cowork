import { t } from '@app/lib/i18n';
import { MobileDrawer } from '@components/app/mobile/MobileDrawer';
import { MediaDeviceRadioItems } from '@core/component/media/media-device-picker';
import SpeakerIcon from '@icon/system/regular/speaker-high.svg';
import { Dropdown, SingleSelectCheck, ToggleSwitch, Tooltip } from '@ui';
import {
  createContext,
  createSignal,
  createUniqueId,
  For,
  type JSX,
  onCleanup,
  Show,
  useContext,
} from 'solid-js';
import { createCallMediaPermissionHelp } from '../primitives/create-call-media-permission-help';
import {
  type CallMediaControlsState,
  createCallMediaSettings,
} from '../primitives/create-call-media-settings';
import { CallMediaPermissionHelp } from '../views/CallMediaPermissionHelp';
import { CallControlBar } from './CallControlBar';

export type { CallMediaControlsState } from '../primitives/create-call-media-settings';

function createMediaControlsState(call: CallMediaControlsState) {
  const permissionHelp = createCallMediaPermissionHelp(call);
  const { error, fire } = createCallMediaSettings();
  const shareAudioDescription = createUniqueId();
  const [shareAudioFocused, setShareAudioFocused] = createSignal(false);
  const shareAudioReason = () => {
    if (call.isScreenSharing()) return t('calls.stopSharingToChange');
    if (call.isConnecting()) return t('calls.availableOnceJoined');
    return undefined;
  };
  const selectMicrophone = (id: string) =>
    fire(() => call.switchAudioInput(id || 'default'));
  const selectSpeaker = (id: string) =>
    fire(() => call.switchAudioOutput(id || 'default'));
  const selectCamera = (id: string) =>
    fire(() =>
      call.switchVideoInput(id || call.videoInputDevices()[0]?.deviceId || '')
    );

  return {
    call,
    permissionHelp,
    error,
    fire,
    shareAudioDescription,
    shareAudioFocused,
    setShareAudioFocused,
    shareAudioReason,
    selectMicrophone,
    selectSpeaker,
    selectCamera,
  };
}

const MediaContext =
  createContext<ReturnType<typeof createMediaControlsState>>();
function useMediaControls() {
  const value = useContext(MediaContext);
  if (!value) throw new Error('Media controls require CallMediaControls.Root');
  return value;
}
function Root(props: {
  media: CallMediaControlsState;
  compact?: boolean;
  unframed?: boolean;
  smallIcons?: boolean;
  showShortcuts?: boolean;
  onSettingsOpenChange?: (open: boolean) => void;
  children?: JSX.Element;
}) {
  const state = createMediaControlsState(props.media);
  return (
    <MediaContext.Provider value={state}>
      <CallControlBar.Root
        compact={props.compact}
        unframed={props.unframed}
        smallIcons={props.smallIcons}
        showShortcuts={props.showShortcuts}
        disabled={props.media.isConnecting()}
        onSettingsOpenChange={props.onSettingsOpenChange}
      >
        {props.children}
        <CallControlBar.Error>{state.error()}</CallControlBar.Error>
      </CallControlBar.Root>
      <CallMediaPermissionHelp controller={state.permissionHelp} />
    </MediaContext.Provider>
  );
}
function MicrophoneControl() {
  const { call, permissionHelp, fire, selectMicrophone, selectSpeaker } =
    useMediaControls();
  return (
    <CallControlBar.Microphone
      muted={call.isAudioMuted()}
      permission={call.microphonePermission?.()}
      onToggle={(event) =>
        fire(() =>
          permissionHelp.request('microphone', false, event.currentTarget)
        )
      }
      mobileContent={
        <div class="space-y-4">
          <div>
            <MobileDrawer.Label>Microphone</MobileDrawer.Label>
            <MobileDrawer.Section>
              <DeviceDrawerOptions
                label="Microphone"
                devices={call.audioInputDevices()}
                selected={call.activeAudioInputDeviceId() ?? ''}
                disabled={call.isConnecting()}
                onSelect={selectMicrophone}
              />
            </MobileDrawer.Section>
          </div>
          <Show when={'setSinkId' in HTMLMediaElement.prototype}>
            <div>
              <MobileDrawer.Label>Speaker</MobileDrawer.Label>
              <MobileDrawer.Section>
                <DeviceDrawerOptions
                  label="Speaker"
                  devices={call.audioOutputDevices()}
                  selected={call.activeAudioOutputDeviceId() ?? ''}
                  disabled={call.isConnecting()}
                  onSelect={selectSpeaker}
                />
              </MobileDrawer.Section>
            </div>
          </Show>
          <Show when={!('setSinkId' in HTMLMediaElement.prototype)}>
            <p class="px-3 text-sm text-ink-muted">
              {t('calls.systemAudioOutput')}
            </p>
          </Show>
          <MobileDrawer.Section>
            <ToggleSwitch
              size="md"
              label="Noise suppression"
              labelClass="order-first flex-1"
              class="min-h-11 w-full px-3 py-2.5 text-sm"
              checked={call.isNoiseSuppressed()}
              disabled={call.isConnecting()}
              onChange={() => fire(call.toggleNoiseSuppression)}
            />
          </MobileDrawer.Section>
        </div>
      }
    >
      <Dropdown.Group>
        <Dropdown.GroupLabel>Microphone</Dropdown.GroupLabel>
        <MediaDeviceRadioItems
          label="Microphone"
          devices={call.audioInputDevices()}
          selected={call.activeAudioInputDeviceId() ?? ''}
          disabled={call.isConnecting()}
          onSelect={selectMicrophone}
        />
      </Dropdown.Group>
      <Show when={'setSinkId' in HTMLMediaElement.prototype}>
        <Dropdown.Separator />
        <Dropdown.Group>
          <Dropdown.GroupLabel>Speaker</Dropdown.GroupLabel>
          <MediaDeviceRadioItems
            label="Speaker"
            devices={call.audioOutputDevices()}
            selected={call.activeAudioOutputDeviceId() ?? ''}
            disabled={call.isConnecting()}
            onSelect={selectSpeaker}
          />
        </Dropdown.Group>
      </Show>
      <Dropdown.Separator />
      <Dropdown.Group>
        <Dropdown.CheckboxItem
          class="flex-row-reverse"
          checked={call.isNoiseSuppressed()}
          disabled={call.isConnecting()}
          closeOnSelect={false}
          onChange={() => fire(call.toggleNoiseSuppression)}
          indicator={
            <span inert aria-hidden="true">
              <ToggleSwitch size="sm" checked={call.isNoiseSuppressed()} />
            </span>
          }
        >
          <span class="flex-1">Noise suppression</span>
        </Dropdown.CheckboxItem>
      </Dropdown.Group>
    </CallControlBar.Microphone>
  );
}
function CameraControl() {
  const { call, permissionHelp, fire, selectCamera } = useMediaControls();
  return (
    <CallControlBar.Camera
      muted={call.isVideoMuted()}
      permission={call.cameraPermission?.()}
      onToggle={(event) =>
        fire(() => permissionHelp.request('camera', false, event.currentTarget))
      }
      mobileContent={
        <div class="space-y-4">
          <div>
            <MobileDrawer.Label>Camera</MobileDrawer.Label>
            <MobileDrawer.Section>
              <DeviceDrawerOptions
                label="Camera"
                devices={call.videoInputDevices()}
                selected={call.activeVideoInputDeviceId() ?? ''}
                disabled={call.isConnecting()}
                onSelect={selectCamera}
              />
            </MobileDrawer.Section>
          </div>
        </div>
      }
    >
      <Dropdown.Group>
        <Dropdown.GroupLabel>Camera</Dropdown.GroupLabel>
        <MediaDeviceRadioItems
          label="Camera"
          devices={call.videoInputDevices()}
          selected={call.activeVideoInputDeviceId() ?? ''}
          disabled={call.isConnecting()}
          onSelect={selectCamera}
        />
      </Dropdown.Group>
    </CallControlBar.Camera>
  );
}
function ScreenControl(props: { unavailable?: boolean }) {
  const {
    call,
    fire,
    shareAudioReason,
    shareAudioFocused,
    setShareAudioFocused,
    shareAudioDescription,
  } = useMediaControls();
  return (
    <CallControlBar.Screen
      sharing={call.isScreenSharing()}
      unavailable={props.unavailable}
      onToggle={() => fire(call.toggleScreenShare)}
      mobileContent={
        <MobileDrawer.Section>
          <ToggleSwitch
            size="md"
            label={<ShareAudioLabel />}
            aria-label="Share audio"
            labelClass="order-first flex-1"
            class="min-h-11 w-full px-3 py-2.5 text-sm"
            checked={call.shareScreenAudio()}
            disabled={call.isConnecting() || call.isScreenSharing()}
            onChange={(checked) => call.setShareScreenAudio(checked)}
          />
        </MobileDrawer.Section>
      }
    >
      <Dropdown.Group>
        <Tooltip
          label={shareAudioReason() ?? ''}
          disabled={!shareAudioReason()}
          open={shareAudioFocused()}
          class="w-full"
          placement="top"
        >
          <Dropdown.CheckboxItem
            ref={(element: HTMLDivElement) => {
              const focus = () => setShareAudioFocused(true);
              const blur = () => setShareAudioFocused(false);
              element.addEventListener('focus', focus);
              element.addEventListener('blur', blur);
              onCleanup(() => {
                element.removeEventListener('focus', focus);
                element.removeEventListener('blur', blur);
              });
            }}
            class="flex-row-reverse"
            classList={{ 'opacity-50': !!shareAudioReason() }}
            aria-label="Share audio"
            aria-disabled={!!shareAudioReason()}
            aria-describedby={
              shareAudioReason() ? shareAudioDescription : undefined
            }
            checked={call.shareScreenAudio()}
            closeOnSelect={false}
            onChange={(checked) => {
              if (!shareAudioReason()) call.setShareScreenAudio(checked);
            }}
            indicator={
              <span inert aria-hidden="true">
                <ToggleSwitch
                  size="sm"
                  checked={call.shareScreenAudio()}
                  disabled={call.isConnecting() || call.isScreenSharing()}
                />
              </span>
            }
          >
            <ShareAudioLabel />
          </Dropdown.CheckboxItem>
          <span id={shareAudioDescription} class="sr-only">
            {shareAudioReason()}
          </span>
        </Tooltip>
      </Dropdown.Group>
    </CallControlBar.Screen>
  );
}
function LeaveControl(props: { onLeave: () => void | Promise<void> }) {
  const { fire } = useMediaControls();
  return <CallControlBar.Leave onLeave={() => fire(props.onLeave)} />;
}

export const CallMediaControls = {
  Root,
  Microphone: MicrophoneControl,
  Camera: CameraControl,
  Screen: ScreenControl,
  Leave: LeaveControl,
};

function DeviceDrawerOptions(props: {
  label: string;
  devices: ReadonlyArray<Pick<MediaDeviceInfo, 'deviceId' | 'label'>>;
  selected: string;
  disabled: boolean;
  onSelect: (id: string) => void;
}) {
  const options = () => [
    { deviceId: '', label: 'System default' },
    ...props.devices
      .filter((device) => device.deviceId !== '')
      .map((device, index) => ({
        deviceId: device.deviceId,
        label: device.label || `${props.label} ${index + 1}`,
      })),
  ];
  return (
    <div role="radiogroup" aria-label={props.label}>
      <For each={options()}>
        {(device) => (
          <MobileDrawer.Item
            role="radio"
            aria-checked={props.selected === device.deviceId}
            disabled={props.disabled}
            onClick={() => props.onSelect(device.deviceId)}
          >
            <span class="min-w-0 flex-1 truncate">{device.label}</span>
            <SingleSelectCheck active={props.selected === device.deviceId} />
          </MobileDrawer.Item>
        )}
      </For>
    </div>
  );
}
function ShareAudioLabel() {
  return (
    <span class="flex min-w-0 flex-1 items-center gap-2">
      <SpeakerIcon class="size-4 shrink-0" />
      <span class="flex-1 text-left">Share audio</span>
    </span>
  );
}
