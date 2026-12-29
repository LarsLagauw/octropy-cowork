/**
 * One computer's page in the call test: the call UI's own client (`mesh`) with
 * a drawn picture instead of a camera and a tone instead of a microphone.
 * `getUserMedia` and `getDisplayMedia` are replaced, so no device can be opened.
 * Nothing is played aloud.
 */
import { Room } from '../../../apps/web/src/features/channel/Call/mesh';
import { onCallFrame } from '../../../apps/web/src/features/channel/Call/mesh/socket';

const frames: { type: string; data: any }[] = [];
onCallFrame((frame) => frames.push(frame));
const events: string[] = [];
for (const level of ['warn', 'error'] as const) {
  const original = console[level];
  console[level] = (...args: unknown[]) => {
    events.push(`${level} ${args.map(String).join(' ')}`);
    original(...args);
  };
}
let room: Room | undefined;
let channel = '';
let audio: AudioContext;
const heard = new Map<MediaStreamTrack, AnalyserNode>();
const shown = new Map<MediaStreamTrack, HTMLVideoElement>();

let drawn = 0;
const drawings: (() => void)[] = [];

/**
 * A hidden page's timers are slowed to some ten a second, so the pictures are
 * drawn by the sound card's clock. What it writes is silence.
 */
function clock() {
  const tick = audio.createScriptProcessor(1024, 0, 1);
  let due = 0;
  tick.onaudioprocess = () => {
    due += 1024 / audio.sampleRate;
    if (due < 1 / 30) return;
    due -= 1 / 30;
    for (const draw of drawings) draw();
  };
  tick.connect(audio.destination);
}

function picture(color: string, width: number, height: number) {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const context = canvas.getContext('2d')!;
  let n = 0;
  const draw = () => {
    drawn++;
    context.fillStyle = color;
    context.fillRect(0, 0, width, height);
    context.fillStyle = 'white';
    context.fillRect((n++ * 8) % width, height - 40, 40, 40);
  };
  draw();
  drawings.push(draw);
  return canvas.captureStream().getVideoTracks()[0];
}

function tone(frequency: number) {
  const source = audio.createOscillator();
  source.frequency.value = frequency;
  const out = audio.createMediaStreamDestination();
  source.connect(out);
  source.start();
  return out.stream.getAudioTracks()[0];
}

/** What this computer's pretend camera and microphone give. */
const mine = { colour: '', hz: 0 };

// On the prototype: WebKit may drop and remake the `mediaDevices` object, and
// what was set on it with it.
MediaDevices.prototype.getUserMedia = async (constraints) =>
  new MediaStream([
    constraints?.video ? picture(mine.colour, 1280, 720) : tone(mine.hz),
  ]);
MediaDevices.prototype.getDisplayMedia = async () =>
  new MediaStream([picture('rgb(255,255,0)', 1920, 1080), tone(1200)]);

async function request(method: string, path: string) {
  const response = await fetch(`/cowork/calls/call/${path}`, { method });
  if (!response.ok) throw new Error(`${method} ${path}: ${response.status}`);
  return response.status === 204 ? null : response.json();
}

async function enter(token: any) {
  channel = token.channelId;
  room = new Room({
    publishDefaults: {
      screenShareEncoding: { maxBitrate: 5_000_000, maxFramerate: 30 },
    },
  });
  for (const name of [
    'participantConnected',
    'participantDisconnected',
    'trackSubscribed',
    'trackMuted',
    'trackUnmuted',
    'trackUnpublished',
    'disconnected',
  ]) {
    room.on(name as any, () => events.push(name));
  }
  room.on('dataReceived' as any, (payload: Uint8Array, _p, _k, topic) =>
    events.push(`data ${topic} ${new TextDecoder().decode(payload)}`)
  );
  await room.connect(token.serverUrl, token.token);
  return token;
}

/** The loudest frequency of a remote sound, without playing it. */
function pitch(track: MediaStreamTrack) {
  let analyser = heard.get(track);
  if (!analyser) {
    analyser = audio.createAnalyser();
    analyser.fftSize = 4096;
    audio.createMediaStreamSource(new MediaStream([track])).connect(analyser);
    heard.set(track, analyser);
  }
  const bins = new Float32Array(analyser.frequencyBinCount);
  analyser.getFloatFrequencyData(bins);
  let best = 0;
  for (let i = 1; i < bins.length; i++) if (bins[i] > bins[best]) best = i;
  return bins[best] < -90
    ? 0
    : Math.round((best * audio.sampleRate) / analyser.fftSize);
}

/** The colour in the middle of a remote picture. */
function look(track: any) {
  let video = shown.get(track.mediaStreamTrack);
  if (!video) {
    video = track.attach() as HTMLVideoElement;
    document.body.appendChild(video);
    shown.set(track.mediaStreamTrack, video);
  }
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 8;
  const context = canvas.getContext('2d')!;
  context.drawImage(video, 0, 0, 8, 8);
  const [r, g, b] = context.getImageData(4, 2, 1, 1).data;
  const colour =
    r > 180 && g > 180 && b < 90
      ? 'yellow'
      : r > 180 && g < 90
        ? 'red'
        : b > 180 && r < 90
          ? 'blue'
          : g > 100 && r < 90
            ? 'green'
            : `${r},${g},${b}`;
  return `${colour} ${video.videoWidth}x${video.videoHeight}`;
}

async function inbound(track: any) {
  const report: RTCStatsReport = await track.receiver.getStats();
  const all = [...(report as any).values()];
  const rtp = all.find((s: any) => s.type === 'inbound-rtp');
  const codec = rtp?.codecId && (report as any).get(rtp.codecId)?.mimeType;
  return {
    codec,
    packets: rtp?.packetsReceived,
    frames: rtp?.framesDecoded,
    lost: rtp?.packetsLost,
  };
}

(window as any).call = {
  events,
  frames,
  /** The addresses this webview would call from. */
  async addresses() {
    const connection = new RTCPeerConnection();
    connection.createDataChannel('x');
    const found: string[] = [];
    const done = new Promise<void>((resolve) => {
      connection.onicecandidate = ({ candidate }) =>
        candidate ? found.push(candidate.candidate.split(' ')[4]) : resolve();
      setTimeout(resolve, 3000);
    });
    await connection.setLocalDescription(await connection.createOffer());
    await done;
    connection.close();
    return [...new Set(found)];
  },
  drawn: () => drawn,
  async ready() {
    audio = new AudioContext();
    await audio.resume();
    clock();
    return audio.state;
  },
  start: async (id: string) => enter(await request('GET', id)),
  join: async (callId: string) =>
    enter(await request('POST', `record/${callId}/join`)),
  decline: (callId: string) => request('POST', `record/${callId}/decline`),
  active: () => request('GET', 'active'),
  record: (callId: string) => request('GET', `record/${callId}`),
  async publish(colour: string, hz: number) {
    Object.assign(mine, { colour, hz });
    await room!.localParticipant.setMicrophoneEnabled(true);
    await room!.localParticipant.setCameraEnabled(true);
  },
  share: async (on: boolean) =>
    void (await room!.localParticipant.setScreenShareEnabled(on, {
      audio: true,
      contentHint: 'detail',
    })),
  mic: async (on: boolean) =>
    void (await room!.localParticipant.setMicrophoneEnabled(on)),
  camera: async (on: boolean) =>
    void (await room!.localParticipant.setCameraEnabled(on)),
  say: (text: string) =>
    room!.localParticipant.publishData(new TextEncoder().encode(text), {
      topic: 'test',
    }),
  async remote() {
    const people = [...(room?.remoteParticipants.values() ?? [])];
    const out: Record<string, any> = {};
    for (const person of people) {
      const seen: Record<string, any> = {};
      for (const [source, publication] of person.publications) {
        const track = publication.track as any;
        seen[source] = {
          muted: publication.isMuted,
          ...(track ? await inbound(track) : {}),
          ...(track?.kind === 'audio'
            ? { hz: pitch(track.mediaStreamTrack) }
            : {}),
          ...(track?.kind === 'video' ? { picture: look(track) } : {}),
        };
      }
      out[person.identity] = seen;
    }
    return out;
  },
  async leave() {
    await room?.disconnect();
    await request('DELETE', channel);
  },
};
