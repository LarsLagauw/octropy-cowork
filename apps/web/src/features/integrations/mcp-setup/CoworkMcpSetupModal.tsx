import { AiChatEmptyState } from '@core/component/AI/component/AIChatEmptyState';
import { createControlledOpenSignal } from '@core/util/createControlledOpenSignal';
import { Dialog, Surface } from '@ui';
import { Show } from 'solid-js';

const [coworkMcpSetupOpen, setCoworkMcpSetupOpen] = createControlledOpenSignal(
  false,
  {
    id: 'cowork-mcp-setup',
  }
);

export const openCoworkMcpSetupModal = () => {
  setCoworkMcpSetupOpen(true);
};

const _closeCoworkMcpSetupModal = () => {
  setCoworkMcpSetupOpen(false);
};

export function CoworkMcpSetupModal() {
  return (
    <Show when={coworkMcpSetupOpen()}>
      <Dialog
        open={coworkMcpSetupOpen()}
        onOpenChange={setCoworkMcpSetupOpen}
        class="w-190"
      >
        <Surface depth={2} class="rounded-xl">
          <div class="*:max-h-[75vh]">
            <AiChatEmptyState />
          </div>
        </Surface>
      </Dialog>
    </Show>
  );
}
