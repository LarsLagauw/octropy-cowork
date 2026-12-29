/**
 * The call client the UI talks to (`./mesh`), with the names it has used since
 * it was LiveKit's. It is small, so nothing is loaded lazily any more.
 */
import * as mesh from './mesh';

type LivekitModule = typeof mesh;

const loaded = Promise.resolve(mesh);

export function loadLivekit(): Promise<LivekitModule> {
  return loaded;
}

export function getLivekit(): LivekitModule {
  return mesh;
}

export const LK_CONNECTION_STATE = mesh.ConnectionState;
export const LK_ROOM_EVENT = mesh.RoomEvent;
export const LK_TRACK_SOURCE = {
  Camera: mesh.TrackSource.Camera,
  Microphone: mesh.TrackSource.Microphone,
  ScreenShare: mesh.TrackSource.ScreenShare,
  ScreenShareAudio: mesh.TrackSource.ScreenShareAudio,
} as const;
/** The reasons that end a call for good; any other one rejoins. */
export const LK_DISCONNECT_REASON = {
  CLIENT_INITIATED: mesh.DisconnectReason.CLIENT_INITIATED,
  DUPLICATE_IDENTITY: mesh.DisconnectReason.DUPLICATE_IDENTITY,
  PARTICIPANT_REMOVED: mesh.DisconnectReason.PARTICIPANT_REMOVED,
  ROOM_DELETED: mesh.DisconnectReason.ROOM_DELETED,
  ROOM_CLOSED: mesh.DisconnectReason.ROOM_CLOSED,
} as const;
