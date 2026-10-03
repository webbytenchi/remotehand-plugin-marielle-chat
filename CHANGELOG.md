# Changelog

All notable changes to RemoteHand Marielle Chat are documented here.

## `0.2.1` - 2026-10-03

### Fixed

- User-authored message text now aligns consistently to the right, including long wrapped messages, matching the existing right-side user avatar and label layout.

### Compatibility

- Requires RemoteHand **v1.3.3 or newer**.
- Uses RemoteHand Plugin API **v1**; the API version is unchanged.
- Marielle Module API remains **v1**.


## `0.2.0` - 2026-10-02

### Added

- Marielle Modules backend host foundation with Module API v1.
- Versioned ZIP module installation from Marielle Chat Settings.
- Module manifest validation, compatibility checks, permission allowlist, enable/disable, and uninstall.
- Separate-process framed JSON IPC with size limits and per-hook timeout.
- Provider-only outgoing-message transformation while preserving the original visible user message.
- Provider-response interception and hidden continuation loop for backend tool workflows.
- Permission-gated typed module jobs for shell execution, local date/time, HTTP GET, and module-scoped Vault memory.
- Versioned module memory history: changed values preserve prior states with replacement timestamps, with up to 50 prior values retained per key.
- Module settings UI with permission review before enabling.
- Dynamic pending-reply activity indicator that shows when Marielle is using a backend module, with safe host-controlled labels for memory, shell, network, and local-tool activity.
- Persistent reply timing metadata: muted total response time beside reply actions, plus cumulative per-module elapsed time in module-usage tooltips.
- Opt-in Debug mode with encrypted per-reply provider/module traces and a clickable Module Trace modal for tool arguments, results, hidden continuations, and per-step timings.
- Module Trace modal includes a Copy trace action for exporting the complete trace to the clipboard.
- Composer clipboard paste for screenshots/images and copied files; pasted items enter the existing encrypted attachment pipeline without auto-sending or pasting file paths.
- Restored Marielle's compact **M** mark for assistant message avatars while keeping the RemoteHand sidebar contribution as a chat-bubble icon.
- Persistent module storage under RemoteHand data rather than inside the replaceable Marielle plugin directory.
- v0.2.0 Module API specification in `docs/V0.2.0-SPEC.md`.

### Improved

- Long code blocks keep their Copy code control reachable while scrolling, with the sticky control bounded inside the code block chrome.
- Module Trace layout keeps its header and footer fixed while only the trace body scrolls.
- Clipboard export accepts traces up to 4 MiB on the Marielle side, matching RemoteHand v1.3.3's generic plugin clipboard limit.

### Security

- Unknown module permissions, unsafe package paths, symbolic links, oversized packages, invalid manifests, incompatible API versions, and unsupported minimum Marielle versions are rejected.
- Modules do not receive Gemini credentials or RemoteHand Vault passphrase/master/session keys.
- Provider-only transformed content is removed before conversations are returned to the panel.
- Hidden provider/tool responses are buffered so control traffic is not streamed into the visible transcript.

### Compatibility

- Requires RemoteHand **v1.3.3 or newer** for the full v0.2.0 experience, including large Module Trace clipboard exports.
- Uses RemoteHand Plugin API **v1**; the API version is unchanged.
- Existing v0.1.0 conversations and attachment-library data remain compatible.

### Verification

- Rust test suite passed with **30 tests and 0 failures** on the completed v0.2.0 feature branch.
- Windows release packaging completed successfully after the final clipboard-paste fix.
- Manual acceptance covered Module installation/use, hidden tool traffic, persistent memory/history, shell jobs, environment discovery, debug traces, large Copy trace, and screenshot paste into the composer.

## `0.1.0` - 2026-10-01

### Added

- Marielle's provider-independent built-in identity with optional user instructions.
- Gemini provider integration with dynamic model discovery and streamed replies.
- First-run Gemini API-key setup with the key stored in RemoteHand Vault.
- Permission-gated Google AI Studio help link opened through RemoteHand's host link service.
- Encrypted local conversation history and private settings in RemoteHand Vault.
- Encrypted saved attachment library using Vault documents and chunked Vault blobs.
- Native file picker, drag-and-drop intake, and multi-file attachment selection.
- PNG, JPEG, WebP, PDF, common text, and source-code attachment support.
- Markdown rendering, fenced code blocks, whole-reply copy, and code-block copy actions.
- Read aloud for Marielle replies with persisted voice selection.
- Image thumbnails and larger attachment previews.
- Collapsible conversation sidebar with persisted state.
- Responsive narrow-width chat layout with overlay sidebar drawer and click-away close behavior.
- Animated in-message “Marielle is thinking…” state before the first streamed token.
- Context tokens meter using Gemini `countTokens` and the selected model's reported input-token limit.
- Gemini Flash-Lite Latest preference for new/default model selection when available.
- RemoteHand theme and Interface typography integration.
- Immediate private-content redaction when RemoteHand Vault locks.

### Compatibility

- Requires RemoteHand **v1.3.2 or newer**.
- Uses RemoteHand Plugin API **v1**.
- Relies on RemoteHand v1.3.2 multi-file `file.open` support and permission-gated `links.open` / `link.open`.
