/** The app's own routes for your profile, friends and teams (`desktop/sync`). */

export type Me = { id: string; name: string; code: string };

export type Person = {
  id: string;
  name: string;
  online: boolean;
  state: 'friend' | 'incoming' | 'outgoing';
  requestId?: string;
  note?: string;
};

export type Team = {
  id: string;
  name: string;
  members: {
    id: string;
    name: string;
    me: boolean;
    friend: boolean;
    online: boolean;
  }[];
};

export async function cowork<T = unknown>(
  method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown
): Promise<T> {
  const response = await fetch(`/cowork/${path}`, {
    method,
    headers: body ? { 'content-type': 'application/json' } : undefined,
    body: body ? JSON.stringify(body) : undefined,
  });
  const answer = await response.json().catch(() => ({}));
  if (!response.ok) {
    throw new Error(answer.error ?? `That did not work (${response.status}).`);
  }
  return answer as T;
}

/** The middle square of a picture as a small JPEG, base64. */
export async function squarePicture(file: File): Promise<string> {
  const image = await createImageBitmap(file);
  const side = Math.min(image.width, image.height);
  const canvas = document.createElement('canvas');
  canvas.width = 256;
  canvas.height = 256;
  const context = canvas.getContext('2d');
  if (!context) throw new Error('Could not read that picture.');
  context.drawImage(
    image,
    (image.width - side) / 2,
    (image.height - side) / 2,
    side,
    side,
    0,
    0,
    256,
    256
  );
  return canvas.toDataURL('image/jpeg', 0.85).split(',')[1];
}
