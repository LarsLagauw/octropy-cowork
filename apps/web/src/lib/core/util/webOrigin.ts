import { isTauri } from './platform';

export function getWebOrigin(): string {
  if (isTauri()) {
    return import.meta.env.MODE === 'development'
      ? 'https://dev.cowork.local'
      : 'https://cowork.local';
  }
  return window.location.origin;
}
