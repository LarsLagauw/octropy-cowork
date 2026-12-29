import {
  SettingsButton,
  SettingsCard,
  SettingsPage,
  SettingsRow,
  SettingsSection,
} from '@app/features/settings/primitives';
import { toast } from '@core/component/Toast/Toast';
import { queryClient } from '@queries/client';
import { useQuery } from '@tanstack/solid-query';
import { Avatar, Button, CopyButton, cn, Input } from '@ui';
import { createSignal, For, type JSX, Show } from 'solid-js';
import { cowork, type Me, type Person, squarePicture, type Team } from './api';

/** Runs a change, says what went wrong, and shows the new state at once. */
async function act(work: () => Promise<unknown>): Promise<boolean> {
  let worked = true;
  try {
    await work();
  } catch (error) {
    worked = false;
    toast.failure(error instanceof Error ? error.message : String(error));
  }
  await queryClient.invalidateQueries({ queryKey: ['cowork'] });
  return worked;
}

function Face(props: {
  id: string;
  name: string;
  online?: boolean;
  version?: number;
}) {
  return (
    <span class="relative shrink-0">
      <Avatar size="lg">
        <Avatar.Image
          // Asked again now and then: a new picture may have arrived.
          src={`/cowork/people/${props.id}/avatar?v=${Math.floor(Date.now() / 60_000)}-${props.version ?? 0}`}
          alt=""
        />
        <Avatar.Fallback>
          {props.name.slice(0, 1).toUpperCase()}
        </Avatar.Fallback>
      </Avatar>
      <Show when={props.online !== undefined}>
        <span
          title={props.online ? 'Online' : 'Offline'}
          class={cn(
            'absolute right-0 bottom-0 size-3 rounded-full border-2 border-surface',
            props.online ? 'bg-success' : 'bg-ink-extra-muted'
          )}
        />
      </Show>
    </span>
  );
}

/** A person in a row: picture, name, and a line under the name. */
function Who(props: {
  id: string;
  name: string;
  online?: boolean;
  note?: string;
}): JSX.Element {
  return (
    <span class="flex min-w-0 items-center gap-3">
      <Face id={props.id} name={props.name} online={props.online} />
      <span class="flex min-w-0 flex-col">
        <span class="truncate">{props.name}</span>
        <Show when={props.note}>
          <span class="text-sm text-ink/60">{props.note}</span>
        </Show>
      </span>
    </span>
  );
}

/** A button that asks once more before doing something hard to undo. */
function Sure(props: { label: string; onConfirm: () => void }) {
  const [asking, setAsking] = createSignal(false);
  return (
    <SettingsButton
      variant={asking() ? 'danger' : 'ghost'}
      onClick={() => {
        if (!asking()) return setAsking(true);
        setAsking(false);
        props.onConfirm();
      }}
      onBlur={() => setAsking(false)}
    >
      {asking() ? `${props.label}?` : props.label}
    </SettingsButton>
  );
}

function YourCode(props: { me: Me }) {
  return (
    <SettingsSection
      title="Your friend code"
      description="Send this to somebody so they can add you. They paste it under “Add a friend”."
    >
      <div class="flex flex-col items-start gap-3">
        <code class="w-full select-all break-all rounded-lg bg-ink/4 p-3 font-mono text-sm text-ink">
          {props.me.code}
        </code>
        <CopyButton
          variant="primary"
          onClick={() => navigator.clipboard.writeText(props.me.code)}
        >
          Copy friend code
        </CopyButton>
      </div>
    </SettingsSection>
  );
}

function You(props: { me: Me }) {
  const [name, setName] = createSignal<string>();
  const [version, setVersion] = createSignal(0);
  let file!: HTMLInputElement;
  const current = () => name() ?? props.me.name;
  const save = (picture?: string | null) =>
    act(() =>
      cowork('PUT', 'profile', { name: current().trim(), picture })
    ).then((ok) => {
      if (ok) {
        setName(undefined);
        setVersion((v) => v + 1);
      }
    });

  return (
    <SettingsSection title="You">
      <SettingsCard>
        <SettingsRow label="Picture">
          <Face id={props.me.id} name={props.me.name} version={version()} />
          <input
            ref={file}
            type="file"
            accept="image/*"
            class="hidden"
            onChange={async (event) => {
              const picked = event.currentTarget.files?.[0];
              event.currentTarget.value = '';
              if (!picked) return;
              try {
                await save(await squarePicture(picked));
              } catch {
                toast.failure('Could not read that picture.');
              }
            }}
          />
          <SettingsButton onClick={() => file.click()}>Change</SettingsButton>
          <SettingsButton onClick={() => save(null)}>Remove</SettingsButton>
        </SettingsRow>
        <SettingsRow label="Name" description="What your friends see.">
          <form
            class="flex items-center gap-2"
            onSubmit={(event) => {
              event.preventDefault();
              void save();
            }}
          >
            <Input
              aria-label="Your name"
              value={current()}
              maxLength={100}
              onInput={(event) => setName(event.currentTarget.value)}
            />
            <Button
              type="submit"
              disabled={!current().trim() || current() === props.me.name}
            >
              Save
            </Button>
          </form>
        </SettingsRow>
      </SettingsCard>
    </SettingsSection>
  );
}

function AddFriend() {
  const [code, setCode] = createSignal('');
  const [note, setNote] = createSignal('');
  return (
    <SettingsSection
      title="Add a friend"
      description="Paste the friend code they sent you. They get a request to accept."
    >
      <form
        class="flex flex-col gap-2"
        onSubmit={async (event) => {
          event.preventDefault();
          const ok = await act(() =>
            cowork('POST', 'people', { code: code(), note: note() })
          );
          if (ok) {
            toast.success('Friend request sent');
            setCode('');
            setNote('');
          }
        }}
      >
        <Input
          aria-label="Their friend code"
          placeholder="SYN1-…"
          value={code()}
          onInput={(event) => setCode(event.currentTarget.value)}
        />
        <div class="flex gap-2">
          <Input
            aria-label="Message"
            placeholder="Add a short message (optional)"
            maxLength={60}
            value={note()}
            onInput={(event) => setNote(event.currentTarget.value)}
          />
          <Button type="submit" variant="primary" disabled={!code().trim()}>
            Add friend
          </Button>
        </div>
      </form>
    </SettingsSection>
  );
}

function Requests(props: { people: Person[] }) {
  return (
    <Show when={props.people.length}>
      <SettingsSection title="Friend requests">
        <SettingsCard>
          <For each={props.people}>
            {(person) => {
              const answer = (accept: boolean) =>
                act(() =>
                  cowork('POST', `people/requests/${person.requestId}`, {
                    accept,
                  })
                );
              return (
                <SettingsRow
                  label={
                    <Who id={person.id} name={person.name} note={person.note} />
                  }
                >
                  <Button variant="primary" onClick={() => answer(true)}>
                    Accept
                  </Button>
                  <SettingsButton onClick={() => answer(false)}>
                    Decline
                  </SettingsButton>
                </SettingsRow>
              );
            }}
          </For>
        </SettingsCard>
      </SettingsSection>
    </Show>
  );
}

function Friends(props: { people: Person[] }) {
  return (
    <SettingsSection title="Friends">
      <SettingsCard>
        <Show
          when={props.people.length}
          fallback={<SettingsRow label="No friends yet" muted />}
        >
          {/* By id, so that a refresh does not reset a row. */}
          <For each={props.people.map((p) => p.id)}>
            {(id) => {
              const person = () => props.people.find((p) => p.id === id);
              return (
                <Show when={person()}>
                  {(p) => (
                    <SettingsRow
                      label={
                        <Who
                          id={id}
                          name={p().name}
                          online={
                            p().state === 'friend' ? p().online : undefined
                          }
                          note={
                            p().state === 'outgoing'
                              ? 'Waiting for them. Keep Cowork open: they see it once theirs has been opened.'
                              : p().online
                                ? 'Online'
                                : 'Offline'
                          }
                        />
                      }
                    >
                      <Sure
                        label="Remove"
                        onConfirm={() =>
                          void act(() => cowork('DELETE', `people/${id}`))
                        }
                      />
                    </SettingsRow>
                  )}
                </Show>
              );
            }}
          </For>
        </Show>
      </SettingsCard>
    </SettingsSection>
  );
}

function TeamCard(props: { team: Team; friends: Person[] }) {
  const [name, setName] = createSignal<string>();
  const current = () => name() ?? props.team.name;
  const path = () => `spaces/${props.team.id}`;
  const invitable = () =>
    props.friends.filter((f) => !props.team.members.some((m) => m.id === f.id));
  return (
    <SettingsCard>
      <SettingsRow
        label={
          <form
            class="flex items-center gap-2"
            onSubmit={async (event) => {
              event.preventDefault();
              if (await act(() => cowork('PATCH', path(), { name: current() })))
                setName(undefined);
            }}
          >
            <Input
              aria-label="Team name"
              value={current()}
              onInput={(event) => setName(event.currentTarget.value)}
            />
            <Show when={current() !== props.team.name}>
              <Button type="submit">Rename</Button>
            </Show>
          </form>
        }
      >
        <Sure
          label="Leave team"
          onConfirm={() =>
            void act(() => cowork('POST', `${path()}/leave`, {}))
          }
        />
      </SettingsRow>
      <For each={props.team.members}>
        {(member) => (
          <SettingsRow
            label={
              <Who
                id={member.id}
                name={member.me ? `${member.name} (you)` : member.name}
                online={member.me ? undefined : member.online}
                note={
                  member.me || member.friend
                    ? undefined
                    : 'Not your friend: you get their changes through others.'
                }
              />
            }
          >
            <Show when={!member.me}>
              <Sure
                label="Remove"
                onConfirm={() =>
                  void act(() =>
                    cowork('DELETE', `${path()}/members/${member.id}`)
                  )
                }
              />
            </Show>
          </SettingsRow>
        )}
      </For>
      <Show when={invitable().length}>
        <SettingsRow label="Invite a friend">
          <div class="flex flex-wrap justify-end gap-2">
            <For each={invitable()}>
              {(friend) => (
                <SettingsButton
                  variant="outline"
                  onClick={() =>
                    void act(() =>
                      cowork('POST', `${path()}/members`, { id: friend.id })
                    )
                  }
                >
                  + {friend.name}
                </SettingsButton>
              )}
            </For>
          </div>
        </SettingsRow>
      </Show>
    </SettingsCard>
  );
}

function Teams(props: { teams: Team[]; friends: Person[] }) {
  const [name, setName] = createSignal('');
  const [chosen, setChosen] = createSignal<string[]>([]);
  return (
    <SettingsSection
      title="Teams"
      description="A shared workspace. Everybody in it gets what is in it, from each other's computers."
    >
      <form
        class="flex flex-col gap-2"
        onSubmit={async (event) => {
          event.preventDefault();
          const ok = await act(() =>
            cowork('POST', 'spaces', { name: name(), members: chosen() })
          );
          if (ok) {
            setName('');
            setChosen([]);
          }
        }}
      >
        <div class="flex gap-2">
          <Input
            aria-label="New team name"
            placeholder="New team name"
            value={name()}
            onInput={(event) => setName(event.currentTarget.value)}
          />
          <Button type="submit" variant="primary" disabled={!name().trim()}>
            Create team
          </Button>
        </div>
        <Show when={props.friends.length}>
          <div class="flex flex-wrap gap-x-4 gap-y-1 text-sm text-ink">
            <For each={props.friends.map((f) => f.id)}>
              {(id) => (
                <label class="flex items-center gap-2">
                  <input
                    type="checkbox"
                    class="accent-accent"
                    checked={chosen().includes(id)}
                    onChange={(event) =>
                      setChosen((all) =>
                        event.currentTarget.checked
                          ? [...all, id]
                          : all.filter((other) => other !== id)
                      )
                    }
                  />
                  {props.friends.find((f) => f.id === id)?.name}
                </label>
              )}
            </For>
          </div>
        </Show>
      </form>
      <For each={props.teams.map((t) => t.id)}>
        {(id) => (
          <Show when={props.teams.find((t) => t.id === id)}>
            {(team) => <TeamCard team={team()} friends={props.friends} />}
          </Show>
        )}
      </For>
    </SettingsSection>
  );
}

/** Settings → Profile & friends. */
export function FriendsSettings() {
  const people = useQuery(() => ({
    queryKey: ['cowork', 'people'],
    queryFn: () =>
      cowork<{ me: Me | null; friends: Person[] }>('GET', 'people'),
    refetchInterval: 2000,
    staleTime: 0,
  }));
  const teams = useQuery(() => ({
    queryKey: ['cowork', 'spaces'],
    queryFn: () => cowork<{ spaces: Team[] }>('GET', 'spaces'),
    enabled: !!people.data?.me,
    refetchInterval: 3000,
    staleTime: 0,
  }));
  const all = () => people.data?.friends ?? [];
  const friends = () => all().filter((p) => p.state === 'friend');

  return (
    <SettingsPage
      title="Profile & friends"
      description="Friends reach each other while Cowork is open on both computers."
    >
      <Show
        when={people.data?.me}
        fallback={
          <SettingsSection>
            <SettingsRow label="Connecting…" muted />
          </SettingsSection>
        }
      >
        {(me) => (
          <>
            <Requests people={all().filter((p) => p.state === 'incoming')} />
            <YourCode me={me()} />
            <AddFriend />
            <Friends people={all().filter((p) => p.state !== 'incoming')} />
            <Teams teams={teams.data?.spaces ?? []} friends={friends()} />
            <You me={me()} />
          </>
        )}
      </Show>
    </SettingsPage>
  );
}
