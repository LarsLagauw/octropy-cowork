import type { SettingsTab } from '@core/constant/SettingsState';
import { useSettingsTabAvailable } from '@core/constant/settingsTabsConfig';
import { Show, Suspense } from 'solid-js';
import { CallSettings } from '../call-settings/call-settings';
import { FriendsSettings } from '../octropy-people/friends-settings';
import { Account } from './Account';
import { Agent } from './Agent';
import { Appearance } from './Appearance';
import { SettingsPageSkeleton } from './components/settings-skeletons';
import { Notifications } from './Notifications';
import { Shortcuts } from './Shortcuts';
import { Tags } from './Tags';
import { TasksSettings } from './TasksSettings';
import { TeamPage } from './Team';
import { TeamGeneral } from './TeamGeneral';
import { TeamMembers } from './TeamMembers';

/** Shared forms for desktop panels and mobile sheet detail pages. */
export function SettingsTabContent(props: {
  tab: SettingsTab;
  phone?: boolean;
  teamId?: string;
}) {
  const isAvailable = useSettingsTabAvailable();
  const isCurrentTab = (tab: SettingsTab) =>
    props.tab === tab && isAvailable(tab);
  return (
    <Suspense fallback={<SettingsPageSkeleton />}>
      <Show when={isCurrentTab('Friends')}>
        <FriendsSettings />
      </Show>
      <Show when={isCurrentTab('Account')}>
        <Account />
      </Show>
      <Show when={isCurrentTab('Calls')}>
        <CallSettings />
      </Show>
      <Show when={isCurrentTab('Tasks')}>
        <TasksSettings />
      </Show>
      <Show when={isCurrentTab('Notifications')}>
        <Notifications />
      </Show>
      <Show when={isCurrentTab('Appearance')}>
        <Appearance />
      </Show>
      <Show when={isCurrentTab('Shortcuts')}>
        <Shortcuts />
      </Show>
      <Show when={isCurrentTab('Team')}>
        <TeamPage>{(team) => <TeamGeneral team={team} />}</TeamPage>
      </Show>
      <Show when={isCurrentTab('Team Members')}>
        <TeamPage teamId={props.teamId}>
          {(team) => <TeamMembers team={team} />}
        </TeamPage>
      </Show>
      <Show when={isCurrentTab('Tags')}>
        <Tags />
      </Show>
      <Show when={isCurrentTab('Agent')}>
        <Agent />
      </Show>
    </Suspense>
  );
}
