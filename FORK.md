# Anarlog, unlocked fork

An unofficial, personal fork of [fastrepl/anarlog](https://github.com/fastrepl/anarlog) (MIT). It is
not affiliated with or endorsed by Fastrepl. The branch `unlocked` is upstream's `desktop_v2.0.3`
release plus a small patch to the native desktop app (`apps/desktop-gpui`).

## What changes

**Local features that upstream keeps behind Pro now work without an account.** These run entirely
on your device, so the lock was only a client-side check:

- Dictation (system-wide shortcut, using your on-device transcription model)
- Dictionary (custom terms)
- Automations (creating, saving and enabling them; Markdown export and Notion work locally, see
  below; Slack, Linear and Google Drive steps still need Anarlog's servers)
- Custom summary templates (create, duplicate, edit sections)
- Auto-start and auto-join for scheduled meetings
- Playback speed
- Alternate app icons
- Chat tools that read local data: recurring meeting history, related meetings, folder material

**Upsells and account nags are removed:**

- "This requires Anarlog Pro / Upgrade" toasts
- Pro trial, trial-ending and referral dialogs
- "Sign in to get the most out of Anarlog" and "Pro features available" sidebar notices
- The "Create account" step in onboarding, and the automatic Pro trial that started after sign-in
- Account, Billing, Referrals, Teams and Cloud Sync pages in settings and search
- "Get Pro" in the summary setup card, greyed-out cloud calendar teasers, and share buttons that
  only lead to a sign-in prompt

**Notion automations use your own Notion integration.** The "Notion update" step and the
"Update project notes in Notion" starter call Notion's API directly with an internal integration
token you paste in Automations (kept in the macOS Keychain), with no Anarlog account. Each meeting
becomes a new page under the chosen page, or a new row in the chosen database (its title property,
and its first date property when there is one), with the notes, summary, action items and the
full transcript. Setup:

1. Create an internal integration at <https://www.notion.so/my-integrations> and copy its token.
2. In Notion, open the target page or database, choose ••• → Connections and add the integration.
3. In Anarlog, open Automations, add a Notion step (or open the Notion starter), paste the token,
   search for the page or database and pick it.

The step runs when its trigger fires (the starter runs after the summary is generated; a custom
automation can also run when the meeting ends). Meeting content goes from your Mac straight to
Notion.

**Automatic updates are off.** The official feed would replace this build with the upstream one.

## What does not change

Features that need Anarlog's hosted services keep upstream's code paths: hosted transcription and
"Anarlog AI" models, Cloud Sync, Teams, sharing, web search in chat, Google/Outlook calendars and
the Slack, Linear and Google Drive automation steps. Nothing here bypasses a server-side check.

The release builds are local-only. They are compiled without upstream's Supabase, PostHog and
Sentry configuration, so Anarlog Cloud sign-in is unavailable and analytics and crash reporting are
off. Use on-device transcription (Soniqo/Parakeet or Apple Speech) and a local or bring-your-own-key
language model (Ollama, LM Studio, OpenAI-compatible servers, or your own API key). The local CLI
and MCP server work as upstream.

The patch is guarded by one constant, `UNLOCKED` in
`apps/desktop-gpui/src/product/account.rs`; search for "Unlocked fork" to see every change.

## Install (Apple Silicon, macOS 15+)

1. Download `Anarlog-unlocked_<version>_aarch64.dmg` from this fork's
   [Releases](../../releases), or the `anarlog-unlocked-macos-silicon` artifact of the latest
   `unlocked-build` workflow run.
2. Quit the official Anarlog and replace `/Applications/Anarlog.app` with this one. It keeps the
   same bundle identifier, so your notes, settings and downloaded models are reused.
3. The build is signed with a self-signed certificate (or ad-hoc when the repository has no
   `MACOS_SIGNING_P12_BASE64` / `MACOS_SIGNING_P12_PASSWORD` secrets), not notarized. A fixed
   certificate keeps Accessibility, Calendar and Keychain permissions across updates; ad-hoc builds
   lose them on every update. Before the first launch, run:
   `xattr -dr com.apple.quarantine /Applications/Anarlog.app`
4. macOS asks again for microphone and system audio access, because the signature differs from the
   official app.

## Build

`.github/workflows/unlocked-build.yaml` builds on GitHub's macOS runners. Pushing to `unlocked`
uploads an artifact; pushing a tag `unlocked-v*` also publishes a release. To follow a new upstream
release, rebase `unlocked` onto the new `desktop_v*` tag and push a new tag.
