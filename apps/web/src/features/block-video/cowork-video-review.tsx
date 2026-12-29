/**
 * The video review as the app mounts it, in the video block and in Drive's
 * detail pane: Cowork comments on the document, and a Comments toggle in the
 * header after Download.
 */

import { t } from '@app/lib/i18n';
import { SidePanel } from '@components/app/side-panel';
import { getDisplayName, tryCoworkId } from '@core/user';
import { VideoReview } from './video-review';
import { useCoworkComments } from './views/cowork-comments';

const displayName = (userId: string) =>
  getDisplayName(tryCoworkId(userId), { emailFallback: 'local-part' }) ||
  t('video.someone');

export function CoworkVideoReview(props: {
  documentId: string;
  videoUrl: string | undefined;
  fileType: string | null | undefined;
  canComment: boolean;
  /** Delete other people's comments (the document's owner). */
  canModerate: boolean;
}) {
  const comments = useCoworkComments({
    documentId: () => props.documentId,
    canComment: () => props.canComment,
    canModerate: () => props.canModerate,
    displayName,
  });

  return (
    <VideoReview
      videoUrl={props.videoUrl}
      fileType={props.fileType}
      comments={comments}
      headerActions={SidePanel.HeaderActions}
    />
  );
}
