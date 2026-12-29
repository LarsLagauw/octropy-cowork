import { cowork } from '@app/features/octropy-people/api';
import { confirmJoiningTeam } from '@app/features/team-invitations/confirm-join-team';
import { t } from '@app/lib/i18n';
import { usePending } from '@app/observability/flow';
import { useUserId } from '@core/context/user';
import { getDisplayName, tryCoworkId } from '@core/user';
import { fireAndForget } from '@core/util/fireAndForget';
import EnvelopeIcon from '@icon/system/regular/envelope.svg';
import PlusIcon from '@icon/system/regular/plus.svg';
import UsersIcon from '@icon/system/regular/users.svg';
import XIcon from '@icon/system/regular/x.svg';
import {
  useJoinTeamMutation,
  useRejectInvitationMutation,
  useUserInvitesQuery,
} from '@queries/team/invitations';
import { useJoinTeamByInviteLinkMutation } from '@queries/team/invite-link';
import { queryClient } from '@queries/client';
import { teamKeys } from '@queries/team/keys';
import {
  useCreateTeamWithInvitesMutation,
  useCurrentTeamQuery,
  useTeamQuery,
  useUserTeamsQuery,
} from '@queries/team/teams';
import type { Team as TeamSummary } from '@service-auth/generated/schemas/team';
import type { TeamInviteDetails } from '@service-auth/generated/schemas/teamInviteDetails';
import { Button, cn, Dialog, Panel } from '@ui';
import { Spinner } from '@ui/components/Spinner';
import { useQuery } from '@tanstack/solid-query';
import {
  type Accessor,
  createMemo,
  createSignal,
  For,
  type JSX,
  Match,
  Show,
  Suspense,
  Switch,
} from 'solid-js';
import { z } from 'zod';
import { SettingsPageSkeleton } from './components/settings-skeletons';
import { SettingsCard, SettingsPage, SettingsSection } from './primitives';
import { TeamInviteLinkSection } from './TeamInviteLinkSection';
import { isTeamAdminOrOwner } from './teamMemberPermissions';

function InviterName(props: { inviterId: string }) {
  const displayName = () => getDisplayName(tryCoworkId(props.inviterId));
  return <span class="font-medium">{displayName()}</span>;
}

function UserInviteRow(props: {
  invite: TeamInviteDetails;
  onAccept: () => void;
  onDecline: () => void;
  isAccepting: boolean;
  isDeclining: boolean;
}) {
  return (
    <div class="flex items-center justify-between gap-3 px-4 py-4">
      <div class="flex items-center gap-3 min-w-0 flex-1">
        <div class="size-8 rounded-full bg-accent/10 flex items-center justify-center shrink-0">
          <EnvelopeIcon class="size-4 text-accent" />
        </div>
        <div class="min-w-0 flex-1">
          <div class="text-sm text-ink">
            <InviterName inviterId={props.invite.invited_by} /> invited you to
            join a team
          </div>
          <div class="text-xs text-ink-muted">as {props.invite.team_role}</div>
        </div>
      </div>
      <div class="flex items-center gap-2 shrink-0">
        <Button
          variant="secondary"
          class="px-2 py-1"
          disabled={props.isAccepting || props.isDeclining}
          onClick={props.onDecline}
        >
          <Show when={props.isDeclining} fallback="Decline">
            <Spinner size="sm" decorative />
          </Show>
        </Button>
        <Button
          variant="primary"
          class="px-2 py-1"
          disabled={props.isAccepting || props.isDeclining}
          onClick={props.onAccept}
        >
          <Show when={props.isAccepting} fallback="Join">
            <Spinner size="sm" decorative />
          </Show>
        </Button>
      </div>
    </div>
  );
}

function TeamInvites() {
  const userInvitesQuery = useUserInvitesQuery();
  const joinTeamMutation = useJoinTeamMutation();
  const rejectMutation = useRejectInvitationMutation();

  const invites = () => userInvitesQuery.data?.invites ?? [];
  // The invite being confirmed: asking first reads billing and may open a
  // dialog, and a second click meanwhile (on any invite: one team at a time)
  // opens no second dialog and sends no second join.
  const [confirming, setConfirming] = createSignal<string>();
  const accept = async (teamInviteId: string) => {
    if (confirming() || joinTeamMutation.isPending) return;
    setConfirming(teamInviteId);
    try {
      if (!(await confirmJoiningTeam())) return;
      joinTeamMutation.mutate({ teamInviteId });
    } finally {
      setConfirming(undefined);
    }
  };

  const isAccepting = (inviteId: string) =>
    confirming() === inviteId ||
    (joinTeamMutation.isPending &&
      joinTeamMutation.variables?.teamInviteId === inviteId);
  const isDeclining = (inviteId: string) =>
    rejectMutation.isPending &&
    rejectMutation.variables?.teamInviteId === inviteId;

  return (
    <SettingsPage title="Team">
      <Show when={invites().length > 0}>
        <SettingsSection
          title="Invitations"
          description="You've been invited to join a team."
        >
          <SettingsCard>
            <For each={invites()}>
              {(invite) => (
                <UserInviteRow
                  invite={invite}
                  onAccept={() => fireAndForget(accept(invite.id), 'team')}
                  onDecline={() =>
                    rejectMutation.mutate({ teamInviteId: invite.id })
                  }
                  isAccepting={isAccepting(invite.id)}
                  isDeclining={isDeclining(invite.id)}
                />
              )}
            </For>
          </SettingsCard>
        </SettingsSection>
      </Show>
    </SettingsPage>
  );
}

const TEAM_NAME_MAX_LENGTH = 50;

export const teamNameSchema = z
  .string()
  .transform((s) => s.trim())
  .pipe(
    z
      .string()
      .min(1, 'Team name is required')
      .max(TEAM_NAME_MAX_LENGTH, 'Team name is too long')
  );

export function CreateTeamDialog(props: {
  open: boolean;
  onClose: () => void;
}) {
  let teamNameInputRef: HTMLInputElement | undefined;
  const [teamName, setTeamName] = createSignal('');
  const [teamNameError, setTeamNameError] = createSignal<string | undefined>(
    undefined
  );
  const createTeamMutation = useCreateTeamWithInvitesMutation();

  const charCountColor = () => {
    const len = teamName().trim().length;
    if (len > TEAM_NAME_MAX_LENGTH) return 'text-failure-ink';
    if (len > TEAM_NAME_MAX_LENGTH - 10) return 'text-alert-ink';
    return 'text-ink-muted';
  };

  const validateTeamName = () => {
    const result = teamNameSchema.safeParse(teamName());
    const error = result.success ? undefined : result.error.issues[0]?.message;
    setTeamNameError(error);
    return result.success;
  };

  const handleTeamNameChange = (value: string) => {
    setTeamName(value);
    if (teamNameError()) {
      setTeamNameError(undefined);
    }
  };

  const handleCreate = () => {
    if (!validateTeamName()) return;

    const result = teamNameSchema.safeParse(teamName());
    if (!result.success) return;

    createTeamMutation.mutate({ name: result.data }, { onSuccess: props.onClose });
  };

  return (
    <Dialog
      open={props.open}
      onOpenChange={(open) => !open && props.onClose()}
      onOpenAutoFocus={(e) => {
        e.preventDefault();
        teamNameInputRef?.focus();
      }}
    >
      <Panel depth={2} class="max-h-[75vh] text-ink rounded-xl">
        <Panel.Header class="px-2 gap-1">
          <Dialog.CloseButton as={Button} variant="ghost" size="icon-sm">
            <XIcon class="size-3.5 touch:size-6 shrink-0 pointer-events-none" />
          </Dialog.CloseButton>
          <Dialog.Title as="span" class="text-sm font-medium p-0 m-0">
            Create Team
          </Dialog.Title>
        </Panel.Header>
        <Panel.Body class="p-3 flex flex-col gap-3">
          <div class="flex flex-col gap-1">
            <div class="flex items-center justify-between">
              <label class="text-sm text-ink-muted">Team name</label>
              <span class={cn('text-xs', charCountColor())}>
                {teamName().length}/{TEAM_NAME_MAX_LENGTH}
              </span>
            </div>
            <input
              ref={teamNameInputRef}
              type="text"
              value={teamName()}
              onInput={(e) => handleTeamNameChange(e.currentTarget.value)}
              onBlur={() => validateTeamName()}
              placeholder="My Team"
              class="settings-input w-full"
              aria-invalid={!!teamNameError()}
            />
            <Show when={teamNameError()}>
              <p class="text-xs text-failure-ink">{teamNameError()}</p>
            </Show>
          </div>
          <div class="flex justify-end gap-1 pt-2">
            <Button
              variant="ghost"
              disabled={createTeamMutation.isPending}
              onClick={props.onClose}
            >
              Cancel
            </Button>
            <Button
              variant="secondary"
              disabled={createTeamMutation.isPending || !!teamNameError()}
              onClick={handleCreate}
            >
              <Show when={createTeamMutation.isPending} fallback="Create Team">
                <Spinner size="sm" decorative />
              </Show>
            </Button>
          </div>
        </Panel.Body>
      </Panel>
    </Dialog>
  );
}

/**
 * Invite people to the team: each pastes the team's invite code into their own
 * app. There is no email to send from here.
 */
export function InviteToTeamDialog(props: {
  teamId: string;
  /** Team admins and owners may replace or turn off the invite code. */
  canManageLink: boolean;
  open: boolean;
  onClose: () => void;
}) {
  return (
    <Dialog open={props.open} onOpenChange={(open) => !open && props.onClose()}>
      <Panel depth={2} class="max-h-[75vh] w-full text-ink rounded-xl">
        <Panel.Header class="px-3 gap-2 mobile:px-5">
          <Dialog.CloseButton as={Button} variant="ghost" size="icon-sm">
            <XIcon class="size-4 touch:size-6 shrink-0 pointer-events-none" />
          </Dialog.CloseButton>
          <Dialog.Title as="span" class="text-base font-medium p-0 m-0">
            Invite to Team
          </Dialog.Title>
        </Panel.Header>
        <Panel.Body>
          <div class="px-5 py-5">
            <TeamInviteLinkSection
              teamId={props.teamId}
              canManage={props.canManageLink}
            />
          </div>
        </Panel.Body>
        <Panel.Footer class="justify-end gap-2 px-4 py-3">
          <Button variant="primary" onClick={props.onClose}>
            Done
          </Button>
        </Panel.Footer>
      </Panel>
    </Dialog>
  );
}

/** Joining with a code somebody sent, and waiting for them to answer. */
function JoinWithCode() {
  const [code, setCode] = createSignal('');
  const join = useJoinTeamByInviteLinkMutation();
  const waiting = useQuery(() => ({
    queryKey: ['cowork', 'team', 'joins'],
    queryFn: async () => {
      const answer = await cowork<{
        joins: { team_id: string; team_name: string }[];
      }>('GET', 'team/joins');
      // The team arrives from their computer, not as an answer: look again.
      void queryClient.invalidateQueries({ queryKey: teamKeys._def });
      return answer.joins;
    },
    refetchInterval: 3000,
    staleTime: 0,
  }));
  const submit = () => {
    const token = code().trim();
    if (!token) return;
    join.mutate(
      { token },
      {
        onSuccess: () => {
          setCode('');
          void waiting.refetch();
        },
      }
    );
  };

  return (
    <SettingsSection title="Join a team">
      <SettingsCard>
        <div class="flex flex-col gap-3 px-6 py-5">
          <Show
            when={waiting.data?.[0]}
            keyed
            fallback={
              <>
                <p class="text-xs text-ink-muted">
                  Paste the invite code a team member sent you.
                </p>
                <div class="flex gap-2">
                  <input
                    aria-label="Invite code"
                    class="settings-input w-full"
                    placeholder="TEAM1.…"
                    value={code()}
                    onInput={(e) => setCode(e.currentTarget.value)}
                    onKeyDown={(e) => e.key === 'Enter' && submit()}
                  />
                  <Button
                    variant="secondary"
                    class="shrink-0"
                    disabled={!code().trim() || join.isPending}
                    onClick={submit}
                  >
                    Join
                  </Button>
                </div>
                <Show when={join.error}>
                  {(error) => (
                    <p class="text-xs text-failure-ink" role="alert">
                      {error().message}
                    </p>
                  )}
                </Show>
              </>
            }
          >
            {(team) => (
              <div class="flex items-center justify-between gap-4">
                <p class="text-sm text-ink-muted" role="status">
                  Waiting to join <span class="text-ink">{team.team_name}</span>
                  . The person who sent the code needs Cowork open.
                </p>
                <Button
                  variant="ghost"
                  class="shrink-0"
                  onClick={() =>
                    fireAndForget(
                      cowork('DELETE', `team/joins/${team.team_id}`).then(() =>
                        waiting.refetch()
                      ),
                      'team-invite'
                    )
                  }
                >
                  Cancel
                </Button>
              </div>
            )}
          </Show>
        </div>
      </SettingsCard>
    </SettingsSection>
  );
}

function EmptyTeamState() {
  const [showCreateModal, setShowCreateModal] = createSignal(false);

  return (
    <SettingsPage title="Team">
      <SettingsSection>
        <SettingsCard>
          <div class="flex flex-col items-center justify-center py-12 text-center px-6">
            <div class="size-12 rounded-full bg-accent/10 flex items-center justify-center mb-4">
              <UsersIcon class="size-6 text-accent" />
            </div>
            <h3 class="text-sm font-medium text-ink mb-1">No team yet</h3>
            <p class="text-xs text-ink-muted max-w-xs mb-4">
              Create a team to collaborate with others and manage access
              together.
            </p>
            <Button variant="primary" onClick={() => setShowCreateModal(true)}>
              <PlusIcon class="size-4" />
              Create Team
            </Button>
          </div>
        </SettingsCard>
      </SettingsSection>

      <JoinWithCode />

      <Show when={showCreateModal()}>
        <CreateTeamDialog
          open={showCreateModal()}
          onClose={() => setShowCreateModal(false)}
        />
      </Show>
    </SettingsPage>
  );
}

/** The viewer's standing on a team, shared by the team settings pages. */
export function useTeamViewer(team: Accessor<TeamSummary>) {
  const userId = useUserId();
  const teamQuery = useTeamQuery(() => team().id);
  const role = createMemo(() => {
    const currentUserId = userId();
    if (!currentUserId) return undefined;

    return teamQuery.data?.members.find(
      (member) => member.user_id === currentUserId
    )?.role;
  });
  return {
    teamQuery,
    role,
    isOwner: () => !!userId() && team().owner_id === userId(),
    isAdminOrOwner: () => isTeamAdminOrOwner(role()),
    // Teams default to letting members invite; only the backend response
    // flips it, so missing data reads as the default.
    allowNonAdminInvites: () =>
      teamQuery.data?.team.allow_non_admin_invites ?? true,
  };
}

function TeamContent(props: {
  teamId?: string;
  children: (team: TeamSummary) => JSX.Element;
}) {
  const userTeamsQuery = useUserTeamsQuery();
  const userInvitesQuery = useUserInvitesQuery();

  const linkedTeamQuery = useCurrentTeamQuery(() => props.teamId !== undefined);
  usePending(
    'settings.linked_team',
    () => props.teamId !== undefined && linkedTeamQuery.isPending
  );

  const team = createMemo(() => {
    if (props.teamId === undefined) return userTeamsQuery.data?.[0];
    // The team endpoint reads the signed-in user's current team. Recheck the
    // returned ID before opening the roster in case membership has changed.
    const linkedTeam = linkedTeamQuery.data?.team;
    return linkedTeam?.id === props.teamId ? linkedTeam : undefined;
  });

  const hasInvites = () => (userInvitesQuery.data?.invites?.length ?? 0) > 0;

  return (
    <Switch>
      <Match when={team()} keyed>
        {(t) => props.children(t)}
      </Match>
      <Match when={props.teamId !== undefined}>
        <SettingsPage title={t('settingsNav.teamMembers')}>
          <p class="text-sm text-ink-muted">
            {t('settingsNav.teamUnavailable')}
          </p>
        </SettingsPage>
      </Match>
      <Match when={hasInvites()}>
        <TeamInvites />
      </Match>
      <Match when={true}>
        <EmptyTeamState />
      </Match>
    </Switch>
  );
}

/**
 * Frame for every page in the Team settings group: renders the page for the
 * viewer's team, or their pending invitations / the create-team prompt when
 * they don't have one.
 */
export function TeamPage(props: {
  teamId?: string;
  children: (team: TeamSummary) => JSX.Element;
}) {
  return (
    // Each state renders its own SettingsPage (scrolling, centered column) so
    // Team matches the Account/Appearance layout.
    <Suspense fallback={<SettingsPageSkeleton label="Loading team" />}>
      <TeamContent teamId={props.teamId}>{props.children}</TeamContent>
    </Suspense>
  );
}
