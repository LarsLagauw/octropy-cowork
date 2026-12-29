/**
 * The WebRTC connection to one other person.
 *
 * Its four media lines are fixed (microphone, camera, screen, the screen's
 * sound) and always open both ways, so switching anything on or off is only a
 * `replaceTrack`: the SDP is exchanged once per connection and never again.
 *
 * One side always offers (the smaller id). The other one asks for the offer,
 * naming the attempt, and asks again as a new attempt when a connection does
 * not come up or is lost, or when the offering side says it starts afresh.
 */

export const SOURCES = [
  'microphone',
  'camera',
  'screen_share',
  'screen_share_audio',
] as const;

export type Source = (typeof SOURCES)[number];

const KINDS = ['audio', 'video', 'video', 'audio'] as const;

/** What the other side has published, and whether it is muted. */
export type MediaState = Partial<Record<Source, { muted: boolean }>>;

export type Signal = { sid: string } & (
  | { kind: 'hello'; epoch: string }
  | { kind: 'restart' }
  | { kind: 'offer' | 'answer'; epoch: string; sdp: string; media: MediaState }
  | { kind: 'media'; media: MediaState }
  | { kind: 'data'; topic: string; payload: string }
);

export type Encoding = Pick<
  RTCRtpEncodingParameters,
  'maxBitrate' | 'maxFramerate' | 'scaleResolutionDownBy'
>;

export type PeerHost = {
  sid: string;
  send: (signal: Signal) => void;
  /** The local track for each of the four lines. */
  tracks: () => (MediaStreamTrack | null)[];
  encodings: () => Encoding[];
  media: () => MediaState;
  remoteTrack: (source: Source, receiver: RTCRtpReceiver) => void;
  remoteMedia: (media: MediaState) => void;
};

/** How often a waiting side asks again, and when it starts over. */
const RETRY_MS = 2_000;
const GIVE_UP_MS = 12_000;

/** Redundant audio and hardware video first; the rest stays as a fallback. */
function preferCodecs(transceiver: RTCRtpTransceiver, kind: string) {
  const first = kind === 'audio' ? 'audio/red' : 'video/h264';
  const codecs = RTCRtpReceiver.getCapabilities?.(kind)?.codecs;
  if (!codecs || !transceiver.setCodecPreferences) return;
  const wanted = (mime: string) => (mime.toLowerCase() === first ? 0 : 1);
  try {
    transceiver.setCodecPreferences(
      [...codecs].sort((a, b) => wanted(a.mimeType) - wanted(b.mimeType))
    );
  } catch {
    // The engine keeps its own order.
  }
}

export class Peer {
  private connection: RTCPeerConnection | undefined;
  private epoch = '';
  /** The page of the offering side that made the current connection. */
  private offerer = '';
  private since = 0;
  private timer: ReturnType<typeof setInterval> | undefined;
  private lines: RTCRtpTransceiver[] = [];
  private syncing: Promise<void> = Promise.resolve();

  constructor(
    private readonly offers: boolean,
    private readonly host: PeerHost
  ) {
    if (offers) {
      // A connection the other side still holds is to a page that is gone.
      host.send({ kind: 'restart', sid: host.sid });
      return;
    }
    this.start();
    this.timer = setInterval(() => this.check(), RETRY_MS);
  }

  private check() {
    const state = this.connection?.connectionState;
    if (state === 'connected') {
      this.since = Date.now();
      return;
    }
    if (state === 'failed' || Date.now() - this.since > GIVE_UP_MS) {
      this.start();
    } else if (!this.connection) {
      this.hello();
    }
  }

  private start() {
    this.drop();
    this.epoch = crypto.randomUUID();
    this.since = Date.now();
    this.hello();
  }

  private hello() {
    this.host.send({ kind: 'hello', epoch: this.epoch, sid: this.host.sid });
  }

  private create() {
    this.drop();
    const connection = new RTCPeerConnection({ bundlePolicy: 'max-bundle' });
    this.connection = connection;
    connection.ontrack = (event) => {
      const line = connection.getTransceivers().indexOf(event.transceiver);
      const source = SOURCES[line];
      if (source) this.host.remoteTrack(source, event.receiver);
    };
    connection.onconnectionstatechange = () => {
      if (connection.connectionState === 'connected') void this.sync();
    };
    return connection;
  }

  async receive(signal: Signal) {
    if (signal.kind === 'media') this.host.remoteMedia(signal.media);
    else if (signal.kind === 'restart') {
      // Its page started afresh: whatever we hold with the old one is dead.
      if (!this.offers && this.connection && signal.sid !== this.offerer)
        this.start();
    } else if (signal.kind === 'hello' && this.offers) await this.offer(signal);
    else if (signal.kind === 'offer' && !this.offers) await this.answer(signal);
    else if (signal.kind === 'answer' && this.offers) {
      if (signal.epoch !== this.epoch) return;
      this.host.remoteMedia(signal.media);
      if (this.connection?.signalingState !== 'have-local-offer') return;
      await this.connection.setRemoteDescription({
        type: 'answer',
        sdp: signal.sdp,
      });
      await this.sync();
    }
  }

  private sendDescription(kind: 'offer' | 'answer') {
    const sdp = this.connection?.localDescription?.sdp;
    if (!sdp) return;
    this.host.send({
      kind,
      sdp,
      epoch: this.epoch,
      media: this.host.media(),
      sid: this.host.sid,
    });
  }

  /** Whether a newer attempt took over while we waited for `connection`. */
  private replaced(connection: RTCPeerConnection): boolean {
    return this.connection !== connection;
  }

  private async offer(hello: { epoch: string }) {
    if (hello.epoch === this.epoch) {
      // Asked again: the offer or its answer got lost.
      if (this.connection?.signalingState === 'have-local-offer')
        this.sendDescription('offer');
      return;
    }
    this.epoch = hello.epoch;
    const connection = this.create();
    this.lines = KINDS.map((kind) =>
      connection.addTransceiver(kind, { direction: 'sendrecv' })
    );
    this.lines.forEach((line, i) => preferCodecs(line, KINDS[i]));
    await this.sync();
    if (this.replaced(connection)) return;
    await connection.setLocalDescription(await connection.createOffer());
    if (!this.replaced(connection)) this.sendDescription('offer');
  }

  private async answer(offer: {
    epoch: string;
    sdp: string;
    media: MediaState;
    sid: string;
  }) {
    if (offer.epoch !== this.epoch) return;
    this.host.remoteMedia(offer.media);
    if (this.connection) {
      this.sendDescription('answer');
      return;
    }
    const connection = this.create();
    this.offerer = offer.sid;
    await connection.setRemoteDescription({ type: 'offer', sdp: offer.sdp });
    if (this.replaced(connection)) return;
    this.lines = connection.getTransceivers();
    this.lines.forEach((line, i) => {
      line.direction = 'sendrecv';
      preferCodecs(line, KINDS[i]);
    });
    await this.sync();
    if (this.replaced(connection)) return;
    await connection.setLocalDescription(await connection.createAnswer());
    if (!this.replaced(connection)) this.sendDescription('answer');
  }

  /** Put the local tracks on their lines, at the rate the call now allows. */
  sync(): Promise<void> {
    this.syncing = this.syncing
      .then(async () => {
        const tracks = this.host.tracks();
        const encodings = this.host.encodings();
        for (const [i, line] of this.lines.entries()) {
          if (line.sender.track !== tracks[i])
            await line.sender.replaceTrack(tracks[i]);
          const parameters = line.sender.getParameters();
          const encoding = parameters.encodings?.[0];
          if (!encoding || !tracks[i]) continue;
          Object.assign(encoding, encodings[i]);
          // A shared screen keeps its text sharp and drops frames instead.
          if (i === 2) parameters.degradationPreference = 'maintain-resolution';
          await line.sender.setParameters(parameters);
        }
      })
      // The connection was closed meanwhile.
      .catch((error) => console.debug('[call] sync', error));
    return this.syncing;
  }

  private drop() {
    this.lines = [];
    this.connection?.close();
    this.connection = undefined;
  }

  close() {
    clearInterval(this.timer);
    this.drop();
  }
}
