import { useRouteParams } from '@app/lib/split-router';
import { useNavigate } from '@solidjs/router';
import { onMount } from 'solid-js';
import { taskSlugRoute } from './routes';
import { TaskRoute } from './TaskRoute';

/** Sign-in, invitations and the other pages of a hosted service: this app goes home. */
export function HomeRedirect() {
  const navigate = useNavigate();
  onMount(() => navigate('/', { replace: true }));
  return null;
}

export function TaskSlugPage() {
  const params = useRouteParams(taskSlugRoute);
  return <TaskRoute taskSlug={params.taskSlug} />;
}

