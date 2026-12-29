import CoworkMark from '@icon/cowork-logo.svg';
import type { JSX } from 'solid-js';

/** The Cowork mark. */
export function CoworkMarkIcon(props: {
  style?: JSX.CSSProperties;
  class?: string;
}) {
  return (
    <CoworkMark aria-hidden="true" class={props.class} style={props.style} />
  );
}

/** The mark on its raised tile, heading sign-in and invite cards. */
export function CoworkMarkTile() {
  return (
    <div
      aria-hidden="true"
      class="flex size-16 items-center justify-center rounded-[18px] text-ink"
      style={{
        background:
          'var(--onboarding-intro-background, linear-gradient(145deg, #171717, #090909 65%))',
        'box-shadow':
          'var(--onboarding-intro-shadow, inset .5px .5px 1px #ffffff1c, inset -.5px -.5px 1px #0008, 0 1px 1px #131313, 0 4px 10px #0005)',
      }}
    >
      <CoworkMarkIcon class="size-8" />
    </div>
  );
}
