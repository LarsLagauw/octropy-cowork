import type { WatermarkDecoratorProps } from '@cowork/lexical-core/nodes/WatermarkNode';
import type { Component } from 'solid-js';

export const Watermark: Component<WatermarkDecoratorProps> = (props) => {
  return (
    <span
      class="select-none cowork-watermark-node text-ink/50"
      inert
      data-watermark
    >
      {props.content}
    </span>
  );
};
