# Changelog

All notable changes to RemoteHand Marielle Chat are documented here.

## `0.3.1` - Unreleased

### Fixed

- Prevent outgoing IPC frame-size failures from oversized chat responses by reserving headroom for duplicated assistant text and compacting oversized conversation-save payloads.
- Compact oversized Live Trace detail and make frame-size diagnostics identify message type, method/event, byte count, and configured limit without logging the payload.
- Make Chat2Hand Live Trace show safe command-category labels from module-provided metadata, with an allowlisted fallback for older module versions.
- Drain shell stdout/stderr beyond the retained-output cap to prevent pipe backpressure from stalling jobs; preserve the 30-second timeout and improve timeout diagnostics and process-tree termination.

### Validation

- Pending combined Windows build and real-stack acceptance testing.

## `0.3.0` - 2026-10-04

### Added

- **Autonomous backend turn engine.** Marielle now owns long-running provider/module turns in the native backend instead of relying on the panel renderer to drive every continuation step.
- **Marielle Module API v2.** Added provider-error inspection, deferred turn callbacks, and generic file-job permissions while retaining compatibility with Module API v1 manifests.
- **Deferred module continuations.** Modules can request a bounded future continuation that Marielle resumes privately in the same turn.
- **Native module file jobs.** Generic file operations now support `exists`, `list`, `read`, `mkdir`, `write`, `append`, and `patch` with explicit `files.read` / `files.write` permissions.
- **Live Trace.** Active turns expose a live provider/module/job timeline independently of Debug mode; detailed sensitive payload capture remains opt-in.
- **Backend turn status.** The panel can recover running/waiting/resuming/completed/failed/cancelled state after renderer remounts.

### Improved

- **Thin panel lifecycle.** The UI submits turns, renders events, and queries status after remount instead of owning the autonomous tool loop.
- **Verified file mutations.** Native `mkdir`, `write`, `append`, and `patch` jobs return host-observed verification metadata.
- **Recoverable file misses.** Expected cases such as missing files/directories or patch targets are returned as structured job results instead of aborting the whole turn.
- **Large-control framing.** Trace, provider continuation, and module-control paths use bounded compaction so large but valid turns stay within host framing limits.
- **Turn activity UX.** The composer disables during active work, Send becomes Stop, and running/waiting/resuming states remain visible through the turn.

### Fixed

- **Renderer-remount continuity.** Active backend turns no longer depend on one specific panel renderer instance remaining mounted.
- **Large final/trace payload handling.** Oversized diagnostics are compacted before storage/transport instead of failing the visible reply path.
- **Native file error handling.** Normal `notFound`, `targetNotFound`, permission, non-file, size, and UTF-8 failures can be surfaced to modules as structured results where appropriate.

### Compatibility

- Requires RemoteHand **v1.3.7 or newer** for host-owned panel session continuity and detached plugin calls.
- Uses RemoteHand Plugin API **v1**.
- Supports Marielle Module API **v1 and v2**; new v0.3.0 capabilities are exposed through API v2.
- Existing conversations, Vault data, and installed API-v1 modules remain compatible.

### Verification

- Rust tests passed with **42 tests and 0 failures** on the final v0.3.0 feature branch.
- Windows release packaging completed successfully.
- Manual acceptance covered autonomous multi-step turns, deferred provider retry, live tracing, native file write/read/patch, structured missing-file recovery, and a multi-file browser-game build using native file jobs.
- The generated Temple of Shadows browser game was opened and played successfully during runtime acceptance.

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
