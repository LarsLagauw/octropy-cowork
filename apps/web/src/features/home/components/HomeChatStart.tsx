import {
  useViewShell,
  ViewShell,
  ViewSidebar,
} from '@app/components/view-shell';
import EmptyStateInboxTrayGraphic from '@design/empty-state-inbox-tray.svg';
import { EmptyStatePanel } from '@ui';
import { Show } from 'solid-js';

/** Desktop Home's idle pane: nothing is open yet. */
export function HomeChatStart() {
  const shell = useViewShell();
  const showHomeTopBar = () =>
    shell.aside.isCollapsed() || shell.aside.isOverlay();
  return (
    <>
      <Show when={showHomeTopBar()}>
        <ViewShell.TopBar>
          <ViewSidebar.Title caret={false}>Home</ViewSidebar.Title>
        </ViewShell.TopBar>
      </Show>
      <EmptyStatePanel
        centered
        graphic={EmptyStateInboxTrayGraphic}
        title="Nothing open"
        description="Pick something from the list, or create something new."
      />
    </>
  );
}
