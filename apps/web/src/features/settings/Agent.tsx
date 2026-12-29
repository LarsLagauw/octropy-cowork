import { toast } from '@core/component/Toast/Toast';
import { useQuery } from '@tanstack/solid-query';
import { CopyButton } from '@ui';
import { For, Show } from 'solid-js';
import { SettingsPage, SettingsSection } from './primitives';

type Connect = { command: string; url: string; token: string };

async function connect(): Promise<Connect> {
  const response = await fetch('/cowork/agents');
  if (!response.ok) throw new Error('Could not read the connection details');
  return response.json();
}

/** One thing to copy, with what it is for. */
function Recipe(props: { title: string; text: string; secret?: boolean }) {
  const copy = () =>
    navigator.clipboard
      .writeText(props.text)
      .catch(() => toast.failure('Could not copy'));
  return (
    <div class="flex flex-col gap-2">
      <div class="flex items-center justify-between gap-3">
        <span class="text-sm font-medium text-ink">{props.title}</span>
        <CopyButton onClick={copy}>Copy</CopyButton>
      </div>
      <pre class="overflow-x-auto rounded-lg border border-edge-muted bg-control p-3 font-mono text-xs text-ink-muted select-text">
        {props.secret
          ? props.text.replace(/Bearer [a-f0-9]+/, 'Bearer ••••••••')
          : props.text}
      </pre>
    </div>
  );
}

/**
 * The "MCP server" tab: how the person's own agents connect to this app. They can read and change
 * what is in Cowork on this computer, as the person, while the app's lock stays on.
 */
export function Agent() {
  const details = useQuery(() => ({
    queryKey: ['cowork', 'agents'],
    queryFn: connect,
  }));
  const quoted = (command: string) => `"${command}" mcp`;
  const recipes = (d: Connect) => [
    {
      title: 'Claude Code',
      text: `claude mcp add --scope user cowork -- ${quoted(d.command)}`,
    },
    { title: 'Codex', text: `codex mcp add cowork -- ${quoted(d.command)}` },
    {
      title: 'Claude Desktop and Cursor (mcpServers in their config file)',
      text: JSON.stringify(
        { mcpServers: { cowork: { command: d.command, args: ['mcp'] } } },
        null,
        2
      ),
    },
    {
      title: 'Clients that call an address',
      text: `${d.url}\nAuthorization: Bearer ${d.token}`,
      secret: true,
    },
  ];
  return (
    <SettingsPage
      title="MCP server"
      description="Let your own agents (Claude Code, Claude Desktop, Codex, Cursor) read and change what is in Cowork on this computer. Anything they write in a shared place is seen by others under your name."
    >
      <SettingsSection title="Connect a client">
        <Show
          when={details.data}
          fallback={
            <p class="text-sm text-ink-muted">
              {details.isError ? 'Not available here.' : 'Loading…'}
            </p>
          }
        >
          {(d) => (
            <div class="flex flex-col gap-5">
              <For each={recipes(d())}>
                {(recipe) => <Recipe {...recipe} />}
              </For>
            </div>
          )}
        </Show>
      </SettingsSection>
    </SettingsPage>
  );
}
