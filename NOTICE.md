# Notice

Octropy Cowork is a modified version of the open source workspace application published by the Macro
project at https://github.com/macro-inc/macro, taken at commit
`2d86135ba261d804377744ce93f55b950b24a2a0` (2026-12-14). It is licensed under the GNU Affero General
Public License, version 3; the full text is in `LICENSE.txt`. Upstream's copyright line, kept in
`apps/web/LICENSE`, reads "Copyright 2023 CoParse, Inc. All rights reserved."; upstream's README
states that the whole project is open source under the AGPL, version 3. Notices in individual files
and folders are kept.

"Macro" and its logos are trademarks of their owner. Octropy Cowork is not made or endorsed by them.

Third-party parts keep their own licences, found next to them in the source tree.

## Changes made (December 2026)

- Runs entirely on the person's own computer, as a macOS app: a local backend (`desktop/server`)
  answers the web app's requests from documents kept on disk, in place of the hosted services.
- People connect to each other directly through the Octropy network (`desktop/link`, `desktop/sync`,
  `desktop/calls`); there are no accounts or servers to sign in to. Teams are joined with invite
  codes.
- All AI features are removed, among them chat with models, agents, AI editing, summaries,
  transcription and AI onboarding. The person's own agents can connect over MCP instead.
- Features that need hosted services or third-party accounts are removed or hidden: email, calendar,
  billing, analytics and telemetry, CRM, passwords, booking, forms, task projects and third-party
  integrations.
- New name, icon and logo: "Octropy Cowork".
- Left out: backend services, infrastructure and other parts of the source tree that the app does not
  use; upstream's email engine (under its own proprietary licence); a commercially licensed font;
  pictures, sounds, test documents and logos belonging to others; and a library under the Elastic
  License.
