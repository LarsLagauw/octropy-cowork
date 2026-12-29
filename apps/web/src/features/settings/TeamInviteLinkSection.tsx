import { toast } from '@core/component/Toast/Toast';
import { writeClipboardData } from '@core/util/dataTransfer';
import { fireAndForget } from '@core/util/fireAndForget';
import { getWebOrigin } from '@core/util/webOrigin';
import ArrowsClockwiseIcon from '@icon/system/regular/arrows-clockwise.svg';
import GearIcon from '@icon/system/regular/gear.svg';
import LinkIcon from '@icon/system/regular/link.svg';
import PowerIcon from '@icon/system/regular/power.svg';
import {
  useCreateTeamInviteLinkMutation,
  useDeleteTeamInviteLinkMutation,
  useTeamInviteLinkQuery,
} from '@queries/team/invite-link';
import { Button, ConfirmDialog, CopyButton, Dropdown } from '@ui';
import { createSignal, Show } from 'solid-js';
import { SettingsActionSkeleton } from './components/settings-skeletons';

/** The page a team invite link opens; see `TeamInviteLinkAcceptance`. */
export function teamInviteLinkUrl(token: string) {
  return `${getWebOrigin()}/app/team-invite?link=${encodeURIComponent(token)}`;
}

/**
 * Copies the invite code: there is no web page to link to, the other person
 * pastes it into their own app. A reset, whose confirm dialog closes, announces
 * the new code's copy with a toast.
 */
async function copyTeamInviteLink(
  token: string,
  options: { announce?: boolean } = {}
) {
  if (await writeClipboardData({ 'text/plain': token })) {
    if (options.announce) toast.success('Invite code copied');
    return true;
  }
  toast.failure('Could not copy the invite code');
  return false;
}

/** Creates the team's link and resolves to its token, or undefined on failure. */
async function createInviteLink(
  createLink: ReturnType<typeof useCreateTeamInviteLinkMutation>,
  teamId: string
) {
  try {
    return await createLink.mutateAsync({ teamId });
  } catch {
    // The mutation reports its own failure.
    return undefined;
  }
}

/**
 * Copies the team's invite link, creating the first one when the team has
 * none. While the link is unknown (it never loaded) the button stays disabled:
 * creating one would replace a link people already share.
 */
export function CopyTeamInviteLinkButton(props: {
  teamId: string;
  class?: string;
}) {
  const linkQuery = useTeamInviteLinkQuery(
    () => props.teamId,
    () => true
  );
  const createLink = useCreateTeamInviteLinkMutation();
  const token = () =>
    linkQuery.isPending ? undefined : (linkQuery.data?.token ?? null);
  const unknown = () => !linkQuery.isPending && linkQuery.data === undefined;
  const handleCopy = async () => {
    const current = token();
    if (current) return copyTeamInviteLink(current);
    if (current !== null || unknown()) return false;
    const created = await createInviteLink(createLink, props.teamId);
    return created ? copyTeamInviteLink(created) : false;
  };
  return (
    <CopyButton
      variant="secondary"
      class={props.class}
      disabled={linkQuery.isPending || createLink.isPending || unknown()}
      onClick={handleCopy}
      icon={<LinkIcon class="size-4" />}
    >
      Copy invite code
    </CopyButton>
  );
}

/**
 * The team's shareable invite link: anyone who opens it can join the team.
 * Anyone who may invite can copy it or create the first one; admins can
 * reset it or turn it off from the settings menu beside it, which breaks
 * links already shared.
 */
export function TeamInviteLinkSection(props: {
  teamId: string;
  canManage: boolean;
}) {
  const linkQuery = useTeamInviteLinkQuery(
    () => props.teamId,
    () => true
  );
  const createLink = useCreateTeamInviteLinkMutation();
  const deleteLink = useDeleteTeamInviteLinkMutation();
  const [confirming, setConfirming] = createSignal<'reset' | 'off'>();

  // Keep the cached link through a failed refetch. When it never loaded, the
  // link is unknown rather than missing: "Create link" would replace a link
  // people already share, so offer a retry instead.
  const link = () => (linkQuery.isPending ? undefined : linkQuery.data);
  const token = () => link()?.token ?? null;
  const unknown = () => !linkQuery.isPending && link() === undefined;
  const busy = () =>
    linkQuery.isPending || createLink.isPending || deleteLink.isPending;

  const handleCopyOrCreate = async () => {
    const current =
      token() ?? (await createInviteLink(createLink, props.teamId));
    return current ? copyTeamInviteLink(current) : false;
  };

  const resetLink = async () => {
    const created = await createInviteLink(createLink, props.teamId);
    if (created) await copyTeamInviteLink(created, { announce: true });
  };

  const handleConfirm = () => {
    if (confirming() === 'reset') {
      fireAndForget(resetLink(), 'team-invite-link');
    } else {
      deleteLink.mutate({ teamId: props.teamId });
    }
    setConfirming(undefined);
  };

  return (
    <>
      <div class="flex items-center justify-between gap-4">
        <div class="flex min-w-0 flex-col gap-1">
          <div class="text-sm font-medium text-ink">Invite code</div>
          <div class="text-sm text-ink-muted">
            <Show when={!unknown()} fallback="Couldn't load the invite code.">
              Send it to the people you want in the team. They paste it under
              Settings, Team. Cowork must be open on your computer and theirs.
            </Show>
          </div>
        </div>
        <Show
          when={!unknown()}
          fallback={
            <Button
              variant="secondary"
              class="shrink-0"
              onClick={() =>
                fireAndForget(linkQuery.refetch(), 'team-invite-link')
              }
            >
              Retry
            </Button>
          }
        >
          <div class="flex shrink-0 items-center gap-1">
            <Show when={props.canManage && token()}>
              <Dropdown>
                <Dropdown.Trigger
                  aria-label="Invite code settings"
                  variant="ghost"
                  size="icon-md"
                  disabled={busy()}
                >
                  <GearIcon class="size-4" />
                </Dropdown.Trigger>
                <Dropdown.Content class="min-w-40">
                  <Dropdown.Group>
                    <Dropdown.Item onSelect={() => setConfirming('reset')}>
                      <ArrowsClockwiseIcon class="size-4" />
                      New code
                    </Dropdown.Item>
                    <Dropdown.Item
                      class="text-failure data-highlighted:text-failure data-highlighted:bg-failure-bg"
                      onSelect={() => setConfirming('off')}
                    >
                      <PowerIcon class="size-4" />
                      Turn off
                    </Dropdown.Item>
                  </Dropdown.Group>
                </Dropdown.Content>
              </Dropdown>
            </Show>
            <Show
              when={!linkQuery.isPending}
              fallback={<SettingsActionSkeleton label="Loading invite code" />}
            >
              <CopyButton
                variant="primary"
                disabled={busy()}
                onClick={handleCopyOrCreate}
                icon={<LinkIcon class="size-4" />}
              >
                <Show when={token()} fallback="Create code">
                  Copy code
                </Show>
              </CopyButton>
            </Show>
          </div>
        </Show>
      </div>
      <ConfirmDialog
        open={!!confirming()}
        onOpenChange={(open) => !open && setConfirming(undefined)}
        title={
          confirming() === 'reset'
            ? 'Make a new invite code'
            : 'Turn off invite codes'
        }
        tone="danger"
        confirmLabel={confirming() === 'reset' ? 'New code' : 'Turn off'}
        onConfirm={handleConfirm}
        body={
          confirming() === 'reset'
            ? 'Codes handed out before stop working and a new one is copied. People who already joined stay on the team.'
            : 'Codes handed out stop working. People who already joined stay on the team.'
        }
      />
    </>
  );
}
