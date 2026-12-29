import { AskCoworkButton } from '@app/features/chat/ChatWithAgentButton';
import { HeaderActionGroup } from '@components/app/HeaderActionGroup';
import { SidePanel } from '@components/app/side-panel';
import { useMarkdownName } from '../component/MarkdownNameProvider';
import { useMarkdownDocument } from '../context/markdown-document-context';

/** Actions shown before Share in a desktop document header. */
export function MarkdownHeaderActions() {
  const { documentId } = useMarkdownDocument();
  const { displayName } = useMarkdownName();

  return (
    <SidePanel.HeaderActions>
      <div class="flex shrink-0 items-center gap-1">
        <HeaderActionGroup label="Actions">
          <AskCoworkButton
            grouped
            entity={{
              type: 'document',
              id: documentId(),
              name: displayName() ?? '',
              fileType: 'md',
            }}
          />
        </HeaderActionGroup>
      </div>
    </SidePanel.HeaderActions>
  );
}
