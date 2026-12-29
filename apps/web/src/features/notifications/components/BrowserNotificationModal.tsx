import { t } from '@app/lib/i18n';
import { toast } from '@core/component/Toast/Toast';
import { isMobile } from '@core/mobile/isMobile';
import Bell from '@icon/system/regular/bell.svg';
import { onCleanup, onMount } from 'solid-js';
import type { SupportedNotificationSettings } from '../notification-settings';
import { notificationsBlockedMessage } from '../notifications-blocked-message';

/** The app's own window has no browser notifications to ask for. */
export const BrowserNotificationModal = () => null;

export function NotificationToastTrigger(props: {
  settings: SupportedNotificationSettings;
}) {
  onMount(() => {
    const toastId = toast.custom(
      {
        // Read as the toast renders, so a language that arrives or changes
        // after the prompt opens reaches its title and buttons too.
        get title() {
          return t('notificationsInbox.promptTitle');
        },
        get dismissLabel() {
          return t('notificationsInbox.promptNotNow');
        },
        icon: Bell,
        color: 'var(--color-accent)',
        content: () => (
          <div class="text-xs text-ink-extra-muted">
            {t('notificationsInbox.promptContent')}
          </div>
        ),
        actions: [
          {
            get label() {
              return t('notificationsInbox.promptAction');
            },
            onClick: async () => {
              try {
                await props.settings.toggle(true);
                if (!props.settings.isEnabled()) {
                  toast.failure(notificationsBlockedMessage());
                }
              } catch (error) {
                console.error('Failed to enable notifications:', error);
              }
              toast.dismiss(toastId);
            },
          },
        ],
      },
      {
        persistent: true,
        region: isMobile() ? 'mobile-prompt-region' : 'prompt-region',
        // Closing the prompt is a decline, so don't ask again on the next load.
        onUserDismiss: () => props.settings.dismissPrompt(),
      }
    );
    // Leaving the app's pages for one without its chrome, such as a booking
    // page, takes the prompt away; it is asked again on the way back.
    onCleanup(() => toast.dismiss(toastId));
  });

  return null;
}
