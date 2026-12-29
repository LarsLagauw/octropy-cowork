/**
 * A call with no server: the part of LiveKit's client API the call UI uses,
 * over one WebRTC connection per other person (`peer.ts`).
 *
 * The media is the webview's own engine, the one LiveKit runs on: Opus, H.264,
 * echo cancellation, noise suppression, congestion control and loss recovery.
 * The app on this computer (`desktop/calls`) says who is in the call, carries
 * the signalling and gets the packets to the other computer.
 */

import { type Encoding, type MediaState, Peer, SOURCES } from './peer';
import { onCallFrame, sendCallFrame, ws } from './socket';
import {
  LocalAudioTrack,
  LocalTrack,
  LocalVideoTrack,
  type Playback,
  RemoteTrack,
  type Track,
  TrackPublication,
  TrackSource,
} from './tracks';

export * from './tracks';

export enum ConnectionState {
  Disconnected = 'disconnected',
  Connecting = 'connecting',
  Connected = 'connected',
  Reconnecting = 'reconnecting',
  SignalReconnecting = 'signalReconnecting',
}

export enum DisconnectReason {
  UNKNOWN_REASON = 0,
  CLIENT_INITIATED = 1,
  DUPLICATE_IDENTITY = 2,
  PARTICIPANT_REMOVED = 4,
  ROOM_DELETED = 5,
  ROOM_CLOSED = 10,
}

export enum RoomEvent {
  ConnectionStateChanged = 'connectionStateChanged',
  Disconnected = 'disconnected',
  Reconnecting = 'reconnecting',
  Reconnected = 'reconnected',
  ParticipantConnected = 'participantConnected',
  ParticipantDisconnected = 'participantDisconnected',
  TrackPublished = 'trackPublished',
  TrackUnpublished = 'trackUnpublished',
  TrackSubscribed = 'trackSubscribed',
  TrackUnsubscribed = 'trackUnsubscribed',
  TrackMuted = 'trackMuted',
  TrackUnmuted = 'trackUnmuted',
  LocalTrackPublished = 'localTrackPublished',
  LocalTrackUnpublished = 'localTrackUnpublished',
  ActiveSpeakersChanged = 'activeSpeakersChanged',
  DataReceived = 'dataReceived',
  RoomMetadataChanged = 'roomMetadataChanged',
}

export type AudioCaptureOptions = MediaTrackConstraints & {
  voiceIsolation?: ConstrainBoolean;
};
export type VideoCaptureOptions = MediaTrackConstraints;
export type ScreenShareCaptureOptions = {
  audio?: boolean | (MediaTrackConstraints & { restrictOwnAudio?: boolean });
  contentHint?: string;
  systemAudio?: 'include' | 'exclude';
};

type RateLimit = {
  maxBitrate: number;
  maxFramerate: number;
  priority?: RTCPriorityType;
};

export type RoomOptions = {
  audioCaptureDefaults?: AudioCaptureOptions;
  videoCaptureDefaults?: VideoCaptureOptions;
  audioOutput?: { deviceId?: string };
  publishDefaults?: { screenShareEncoding?: RateLimit };
};

const CONNECT_TIMEOUT_MS = 10_000;
/** What a camera picture is sent at to one person. */
const CAMERA_BITRATE = 1_700_000;
const SCREEN_LIMIT: RateLimit = { maxBitrate: 5_000_000, maxFramerate: 30 };

export class Participant {
  identity = '';
  sid = '';
  name = '';
  readonly attributes: Record<string, string> = {};
  readonly isAgent = false;
  readonly isSpeaking = false;
  readonly publications = new Map<TrackSource, TrackPublication>();

  getTrackPublication(source: TrackSource) {
    return this.publications.get(source);
  }
}

export class RemoteParticipant extends Participant {
  readonly playback: Playback = { volume: 1 };
  private media: MediaState = {};
  private readonly tracks = new Map<TrackSource, RemoteTrack>();

  constructor(
    private readonly room: Room,
    id: string,
    name: string
  ) {
    super();
    this.identity = id;
    this.sid = id;
    this.name = name;
    this.playback.device = room.outputDevice;
  }

  setVolume(volume: number, _source?: TrackSource) {
    this.playback.volume = volume;
    this.replay();
  }

  getVolume(_source?: TrackSource) {
    return this.playback.volume;
  }

  replay() {
    for (const track of this.tracks.values()) track.replay();
  }

  setTrack(source: TrackSource, receiver: RTCRtpReceiver) {
    this.tracks.get(source)?.detach();
    this.tracks.set(source, new RemoteTrack(source, receiver, this.playback));
    this.update();
  }

  setMedia(media: MediaState) {
    this.media = media;
    this.update();
  }

  /** Publications are what they say they publish, with the track once here. */
  private update() {
    for (const source of SOURCES) {
      const state = this.media[source];
      const track = this.tracks.get(source);
      let publication = this.publications.get(source);
      if (!state) {
        if (!publication) continue;
        this.publications.delete(source);
        this.room.emit(RoomEvent.TrackUnpublished, publication, this);
        continue;
      }
      if (!publication) {
        publication = new TrackPublication(source, undefined, state.muted);
        this.publications.set(source, publication);
        this.room.emit(RoomEvent.TrackPublished, publication, this);
      }
      if (publication.track !== track) {
        publication.track = track;
        this.room.emit(RoomEvent.TrackSubscribed, track, publication, this);
      }
      if (publication.isMuted !== state.muted) {
        publication.isMuted = state.muted;
        const event = state.muted
          ? RoomEvent.TrackMuted
          : RoomEvent.TrackUnmuted;
        this.room.emit(event, publication, this);
      }
    }
  }
}

export class LocalParticipant extends Participant {
  private queue: Promise<unknown> = Promise.resolve();

  constructor(private readonly room: Room) {
    super();
    this.sid = crypto.randomUUID();
  }

  /** One capture at a time, so a quick off never overtakes a slow on. */
  private enqueue<T>(task: () => Promise<T>): Promise<T> {
    const run = this.queue.then(task);
    this.queue = run.catch(() => {});
    return run;
  }

  setMicrophoneEnabled(enabled: boolean, options?: AudioCaptureOptions) {
    return this.enqueue(async () => {
      const publication = this.publications.get(TrackSource.Microphone);
      const track = publication?.track?.mediaStreamTrack;
      if (publication && (!enabled || track?.readyState === 'live')) {
        if (track) track.enabled = enabled;
        this.mute(publication, !enabled);
        return publication;
      }
      if (!enabled) return publication;
      return this.capture({
        audio: { ...this.room.options.audioCaptureDefaults, ...options },
      });
    });
  }

  setCameraEnabled(enabled: boolean, options?: VideoCaptureOptions) {
    return this.enqueue(async () => {
      const publication = this.publications.get(TrackSource.Camera);
      const live =
        publication?.track?.mediaStreamTrack.readyState === 'live' &&
        !publication.isMuted;
      if (!enabled) {
        if (!publication) return publication;
        // Stopped, so the camera's light goes out.
        publication.track?.stop();
        this.mute(publication, true);
        return publication;
      }
      if (live) return publication;
      return this.capture({ video: this.cameraConstraints(options) });
    });
  }

  private cameraConstraints(options?: VideoCaptureOptions) {
    return {
      width: { ideal: 1280 },
      height: { ideal: 720 },
      frameRate: { ideal: 30 },
      ...this.room.options.videoCaptureDefaults,
      ...options,
    };
  }

  private async capture(constraints: MediaStreamConstraints) {
    const stream = await navigator.mediaDevices.getUserMedia(constraints);
    const [media] = stream.getTracks();
    const audio = media.kind === 'audio';
    const track = audio
      ? new LocalAudioTrack(media)
      : new LocalVideoTrack(media);
    return this.publish(
      track,
      audio ? TrackSource.Microphone : TrackSource.Camera
    );
  }

  setScreenShareEnabled(
    enabled: boolean,
    options: ScreenShareCaptureOptions = {}
  ) {
    return this.enqueue(async () => {
      if (!enabled) {
        this.unpublish(TrackSource.ScreenShare);
        this.unpublish(TrackSource.ScreenShareAudio);
        return undefined;
      }
      const stream = await navigator.mediaDevices.getDisplayMedia({
        video: { frameRate: { ideal: 30 } },
        audio: options.audio ?? false,
      });
      const [picture] = stream.getVideoTracks();
      const [sound] = stream.getAudioTracks();
      if (options.contentHint) picture.contentHint = options.contentHint;
      // The system's own "stop sharing".
      picture.addEventListener('ended', () => {
        void this.setScreenShareEnabled(false);
      });
      if (sound) {
        this.publish(new LocalAudioTrack(sound), TrackSource.ScreenShareAudio);
      }
      return this.publish(
        new LocalVideoTrack(picture),
        TrackSource.ScreenShare
      );
    });
  }

  async publishTrack(
    track: LocalTrack | MediaStreamTrack,
    options: { source?: TrackSource } = {}
  ) {
    const local = track instanceof LocalTrack ? track : new LocalTrack(track);
    return this.publish(local, options.source ?? local.source);
  }

  private publish(track: Track, source: TrackSource) {
    if (this.room.state === ConnectionState.Disconnected) {
      track.stop();
      return undefined;
    }
    track.source = source;
    let publication = this.publications.get(source);
    if (publication) {
      if (publication.track !== track) publication.track?.stop();
      publication.track = track;
      this.mute(publication, false);
      this.room.changed();
    } else {
      publication = new TrackPublication(source, track);
      this.publications.set(source, publication);
      this.room.changed();
      this.room.emit(RoomEvent.LocalTrackPublished, publication, this);
    }
    return publication;
  }

  private unpublish(source: TrackSource) {
    const publication = this.publications.get(source);
    if (!publication) return;
    publication.track?.stop();
    this.publications.delete(source);
    this.room.changed();
    this.room.emit(RoomEvent.LocalTrackUnpublished, publication, this);
  }

  private mute(publication: TrackPublication, muted: boolean) {
    if (publication.isMuted === muted) return;
    publication.isMuted = muted;
    this.room.changed();
    const event = muted ? RoomEvent.TrackMuted : RoomEvent.TrackUnmuted;
    this.room.emit(event, publication, this);
  }

  /** Recapture on another microphone or camera, keeping it muted or not. */
  switchDevice(source: 'microphone' | 'camera', deviceId: string) {
    return this.enqueue(async () => {
      const publication = this.publications.get(source);
      if (!publication) return;
      const muted = publication.isMuted;
      const exact = { deviceId: { exact: deviceId } };
      if (source === 'camera') {
        if (!muted)
          await this.capture({ video: this.cameraConstraints(exact) });
        return;
      }
      await this.capture({
        audio: { ...this.room.options.audioCaptureDefaults, ...exact },
      });
      const track = publication.track?.mediaStreamTrack;
      if (track) track.enabled = !muted;
      this.mute(publication, muted);
    });
  }

  /** The tracks for a connection's four lines, in their order. */
  lines(): (MediaStreamTrack | null)[] {
    return SOURCES.map((source) => {
      const track = this.publications.get(source)?.track?.mediaStreamTrack;
      return track?.readyState === 'live' ? track : null;
    });
  }

  media(): MediaState {
    return Object.fromEntries(
      [...this.publications].map(([source, p]) => [
        source,
        { muted: p.isMuted },
      ])
    );
  }

  async publishData(
    data: Uint8Array,
    options: {
      topic?: string;
      reliable?: boolean;
      destinationIdentities?: string[];
    } = {}
  ) {
    this.room.send(
      {
        kind: 'data',
        topic: options.topic ?? '',
        payload: btoa(String.fromCharCode(...data)),
        sid: this.sid,
      },
      options.destinationIdentities
    );
  }

  stopAll() {
    for (const publication of this.publications.values())
      publication.track?.stop();
    this.publications.clear();
  }
}

type Listener = (...args: any[]) => void;
type Person = { id: string; name: string };

export class Room {
  state = ConnectionState.Disconnected;
  /** Nothing sets it: there is no server. */
  readonly metadata: string | undefined = undefined;
  readonly localParticipant: LocalParticipant;
  readonly remoteParticipants = new Map<string, RemoteParticipant>();
  outputDevice: string | undefined;

  private readonly listeners = new Map<RoomEvent, Set<Listener>>();
  private readonly peers = new Map<string, Peer>();
  private readonly devices = new Map<MediaDeviceKind, string>();
  private channel = '';
  private unlisten: (() => void) | undefined;
  private answered: (() => void) | undefined;

  constructor(readonly options: RoomOptions = {}) {
    this.localParticipant = new LocalParticipant(this);
    this.outputDevice = options.audioOutput?.deviceId;
  }

  static async getLocalDevices(kind: MediaDeviceKind) {
    const devices = await navigator.mediaDevices.enumerateDevices();
    return devices.filter((device) => device.kind === kind);
  }

  on(event: RoomEvent, listener: Listener) {
    let listeners = this.listeners.get(event);
    if (!listeners) {
      listeners = new Set();
      this.listeners.set(event, listeners);
    }
    listeners.add(listener);
    return this;
  }

  off(event: RoomEvent, listener: Listener) {
    this.listeners.get(event)?.delete(listener);
    return this;
  }

  removeAllListeners() {
    this.listeners.clear();
    return this;
  }

  emit(event: RoomEvent, ...args: unknown[]) {
    for (const listener of [...(this.listeners.get(event) ?? [])])
      listener(...args);
  }

  private setState(state: ConnectionState) {
    if (this.state === state) return;
    this.state = state;
    this.emit(RoomEvent.ConnectionStateChanged, state);
  }

  /** The token is the channel: the app already joined us to its call. */
  async connect(_serverUrl: string, channel: string) {
    this.channel = channel;
    this.setState(ConnectionState.Connecting);
    const ready = () => sendCallFrame({ type: 'ready', channel });
    await new Promise<void>((resolve, reject) => {
      const timer = setTimeout(
        () => reject(new Error('The call did not answer')),
        CONNECT_TIMEOUT_MS
      );
      this.answered = () => {
        clearTimeout(timer);
        resolve();
      };
      const stop = onCallFrame((frame) => this.hear(frame));
      ws.addEventListener('open', ready);
      this.unlisten = () => {
        stop();
        ws.removeEventListener('open', ready);
      };
      ready();
    });
  }

  private hear({ type, data }: { type: string; data: any }) {
    if (data?.channel !== this.channel) return;
    if (type === 'peers') this.meet(data.me, data.peers);
    else if (type === 'signal') this.signal(data.from, data.data);
    else if (type === 'not_in_call') {
      // The app let this call go (the computer slept): join again.
      this.close(DisconnectReason.UNKNOWN_REASON);
    }
  }

  private meet(me: Person, others: Person[]) {
    const joining = this.state === ConnectionState.Connecting;
    this.localParticipant.identity = me.id;
    this.localParticipant.name = me.name;
    for (const { id, name } of others) {
      const known = this.remoteParticipants.get(id);
      if (known) {
        known.name = name;
        continue;
      }
      const participant = new RemoteParticipant(this, id, name);
      this.remoteParticipants.set(id, participant);
      this.peers.set(id, this.connectTo(participant, me.id < id));
      if (!joining) this.emit(RoomEvent.ParticipantConnected, participant);
    }
    for (const [id, participant] of this.remoteParticipants) {
      if (others.some((other) => other.id === id)) continue;
      this.peers.get(id)?.close();
      this.peers.delete(id);
      this.remoteParticipants.delete(id);
      this.emit(RoomEvent.ParticipantDisconnected, participant);
    }
    // The rates depend on how many there are.
    for (const peer of this.peers.values()) void peer.sync();
    if (!joining) return;
    this.setState(ConnectionState.Connected);
    this.answered?.();
  }

  private connectTo(participant: RemoteParticipant, offers: boolean) {
    return new Peer(offers, {
      sid: this.localParticipant.sid,
      send: (data) =>
        sendCallFrame({
          type: 'signal',
          channel: this.channel,
          to: participant.identity,
          data,
        }),
      tracks: () => this.localParticipant.lines(),
      encodings: () => this.encodings(),
      media: () => this.localParticipant.media(),
      remoteTrack: (source, receiver) => participant.setTrack(source, receiver),
      remoteMedia: (media) => participant.setMedia(media),
    });
  }

  private signal(from: string, signal: any) {
    const participant = this.remoteParticipants.get(from);
    if (!participant) return;
    participant.sid = signal.sid;
    if (signal.kind === 'data') {
      const payload = Uint8Array.from(atob(signal.payload), (c) =>
        c.charCodeAt(0)
      );
      this.emit(
        RoomEvent.DataReceived,
        payload,
        participant,
        undefined,
        signal.topic
      );
      return;
    }
    this.peers
      .get(from)
      ?.receive(signal)
      .catch((error) => console.warn('[call] signalling failed', error));
  }

  send(signal: object, to?: string[]) {
    for (const id of to ?? this.peers.keys())
      sendCallFrame({
        type: 'signal',
        channel: this.channel,
        to: id,
        data: signal,
      });
  }

  /** What is published here changed. */
  changed() {
    for (const peer of this.peers.values()) void peer.sync();
    this.send({
      kind: 'media',
      media: this.localParticipant.media(),
      sid: this.localParticipant.sid,
    });
  }

  /**
   * Every person is sent a copy of their own, so each copy gets smaller as the
   * call grows. Below these caps each connection adapts to its own path.
   */
  private encodings(): Encoding[] {
    const others = Math.max(1, this.remoteParticipants.size);
    const screen =
      this.options.publishDefaults?.screenShareEncoding ?? SCREEN_LIMIT;
    const share = (rate: number) => Math.round(rate / Math.sqrt(others));
    return [
      { maxBitrate: 48_000 },
      {
        maxBitrate: share(CAMERA_BITRATE),
        scaleResolutionDownBy: others > 3 ? 2 : 1,
      },
      {
        maxBitrate: share(screen.maxBitrate),
        maxFramerate: screen.maxFramerate,
      },
      { maxBitrate: 128_000 },
    ];
  }

  getActiveDevice(kind: MediaDeviceKind) {
    return this.devices.get(kind);
  }

  async switchActiveDevice(kind: MediaDeviceKind, deviceId: string) {
    this.devices.set(kind, deviceId);
    if (kind === 'audiooutput') {
      this.outputDevice = deviceId;
      for (const participant of this.remoteParticipants.values()) {
        participant.playback.device = deviceId;
        participant.replay();
      }
      return;
    }
    await this.localParticipant.switchDevice(
      kind === 'audioinput' ? 'microphone' : 'camera',
      deviceId
    );
  }

  private close(reason: DisconnectReason) {
    if (this.state === ConnectionState.Disconnected) return;
    this.unlisten?.();
    for (const peer of this.peers.values()) peer.close();
    this.peers.clear();
    this.remoteParticipants.clear();
    this.localParticipant.stopAll();
    this.setState(ConnectionState.Disconnected);
    // A connect still waiting returns; its caller sees the room is gone.
    this.answered?.();
    this.emit(RoomEvent.Disconnected, reason);
  }

  async disconnect() {
    this.close(DisconnectReason.CLIENT_INITIATED);
  }
}
