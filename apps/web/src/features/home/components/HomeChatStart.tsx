import {
  useViewShell,
  ViewShell,
  ViewSidebar,
} from '@app/components/view-shell';
import CoworkLockup from '@icon/cowork-lockup.svg';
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
        graphic={CoworkLockup}
        graphicClass="h-24 w-72 mb-6 text-ink opacity-100"
        description="Pick something from the list, or create something new."
      />
    </>
  );
}
