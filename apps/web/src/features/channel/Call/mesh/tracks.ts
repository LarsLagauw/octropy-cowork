/** Tracks and publications, shaped as the call UI reads them from LiveKit. */

export const TrackSource = {
  Camera: 'camera',
  Microphone: 'microphone',
  ScreenShare: 'screen_share',
  ScreenShareAudio: 'screen_share_audio',
  Unknown: 'unknown',
} as const;

export type TrackSource = (typeof TrackSource)[keyof typeof TrackSource];

export type TrackKind = 'audio' | 'video';

/** Where remote sound plays and how loud. */
export type Playback = { device?: string; volume: number };

type SinkElement = HTMLMediaElement & {
  setSinkId?: (id: string) => Promise<void>;
};

export class Track {
  static readonly Source = TrackSource;
  static readonly Kind = { Audio: 'audio', Video: 'video' } as const;

  readonly mediaStream: MediaStream;
  private readonly elements = new Set<SinkElement>();

  constructor(
    public source: TrackSource,
    readonly mediaStreamTrack: MediaStreamTrack,
    readonly playback: Playback = { volume: 1 }
  ) {
    this.mediaStream = new MediaStream([mediaStreamTrack]);
  }

  get kind(): TrackKind {
    return this.mediaStreamTrack.kind as TrackKind;
  }

  attach(): HTMLMediaElement {
    const element = document.createElement(this.kind) as SinkElement;
    element.autoplay = true;
    element.setAttribute('playsinline', '');
    // Pictures are silent; their sound is a track of its own.
    element.muted = this.kind === 'video';
    element.srcObject = this.mediaStream;
    this.elements.add(element);
    this.apply(element);
    element.play?.()?.catch(() => {});
    return element;
  }

  detach(element?: HTMLMediaElement) {
    for (const attached of element ? [element] : [...this.elements]) {
      attached.srcObject = null;
      this.elements.delete(attached as SinkElement);
    }
    return element;
  }

  private apply(element: SinkElement) {
    if (this.kind !== 'audio') return;
    element.volume = this.playback.volume;
    if (this.playback.device)
      element.setSinkId?.(this.playback.device)?.catch(() => {});
  }

  /** The volume or the speaker changed. */
  replay() {
    for (const element of this.elements) this.apply(element);
  }

  stop() {
    this.mediaStreamTrack.stop();
    this.detach();
  }
}

/** A track captured here. The constraints are what LiveKit's constructor takes. */
export class LocalTrack extends Track {
  constructor(
    mediaStreamTrack: MediaStreamTrack,
    _constraints?: MediaTrackConstraints,
    _userProvided?: boolean
  ) {
    super(TrackSource.Unknown, mediaStreamTrack);
  }
}

export class LocalAudioTrack extends LocalTrack {}
export class LocalVideoTrack extends LocalTrack {}

export class RemoteTrack extends Track {
  constructor(
    source: TrackSource,
    readonly receiver: RTCRtpReceiver,
    playback: Playback
  ) {
    super(source, receiver.track, playback);
  }
}

export type RemoteAudioTrack = RemoteTrack;

export class TrackPublication {
  isEnabled = true;
  isMuted = false;
  track: Track | undefined;

  constructor(
    readonly source: TrackSource,
    track?: Track,
    isMuted = false
  ) {
    this.track = track;
    this.isMuted = isMuted;
  }

  get kind(): TrackKind {
    return this.source === 'microphone' || this.source === 'screen_share_audio'
      ? 'audio'
      : 'video';
  }

  get audioTrack() {
    return this.kind === 'audio' ? this.track : undefined;
  }

  get isSubscribed() {
    return !!this.track;
  }
}

export type LocalTrackPublication = TrackPublication;
