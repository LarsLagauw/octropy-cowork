import { ContinueButton } from './controls';
import { FeatureOverview } from './feature-overview';

export function VisionStep(props: {
  accent: string;
  onContinue: (features: string[]) => void;
}) {
  return (
    <FeatureOverview accent={props.accent} onContinue={props.onContinue} />
  );
}

export function SecurityStep(props: {
  githubStars: number | undefined;
  onContinue: () => void;
}) {
  return (
    <div class="mx-auto flex w-full max-w-lg flex-col items-center py-2 text-center sm:py-4">
      <ContinueButton label="Continue" onClick={props.onContinue} />
    </div>
  );
}
