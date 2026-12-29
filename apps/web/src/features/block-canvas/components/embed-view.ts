import type { DocumentGeometry } from '@cowork/graphics';
export type CanvasEmbedViewProps = {
  geometry: DocumentGeometry;
  active: boolean;
  onExit: () => void;
};
