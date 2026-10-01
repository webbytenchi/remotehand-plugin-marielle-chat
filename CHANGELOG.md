# Changelog

All notable changes to RemoteHand Marielle Chat are documented here.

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
