# RemoteHand Marielle Chat

Marielle Chat is a RemoteHand-native conversational companion plugin.

Repository: `webbytenchi/remotehand-plugin-marielle-chat`

## Status

**v0.3.0 is the current release target. It keeps RemoteHand Plugin API v1, advances Marielle Modules to API v2, and moves autonomous provider/module turns into the native backend so work can continue across panel renderer remounts.**

Marielle Modules remain permission-gated backend extensions. v0.3.0 adds deferred callbacks, provider-error inspection, native file jobs, live turn tracing, and backend-owned turn status without adding module-specific behavior to the public Marielle Chat core.

The first provider is Gemini, but Marielle's identity is deliberately independent from Gemini so additional providers can be added later without redefining Marielle.

## Current scope

- provider-independent built-in Marielle identity
- default user instructions: “Be a warm and helpful companion.”
- optional user-editable instructions layered on top of the Marielle identity
- Gemini as the first provider
- Gemini API key stored in RemoteHand Vault
- first-run setup prompts for the Gemini API key after Vault access and keeps setup visible until Gemini models can be loaded
- first-run setup opens Google AI Studio's Gemini API key page in the system browser through RemoteHand's permission-gated external-link host service
- dynamic Gemini model discovery and model selector
- streamed Gemini responses
- encrypted local conversation history in RemoteHand Vault
- encrypted saved attachment library and Vault blob storage
- image/PDF/common text and code attachments
- saved attachment browsing and reuse
- native drag-and-drop attachment intake
- Ctrl+V / Paste attachment intake for screenshots, clipboard images, and copied files, using the same encrypted attachment pipeline
- Markdown and code rendering
- icon-only whole-reply and code-block copy actions
- sticky Copy code control for long code blocks so the action remains reachable while scrolling within the conversation
- opt-in Debug mode with encrypted provider/module traces and large plain-text Copy trace export
- Read aloud for Marielle replies using WebView/browser speech synthesis
- female-preferred automatic voice selection plus a persisted Read aloud voice selector in Settings
- unified side-by-side attachment tiles in user messages: image thumbnails for images, file/extension icons for non-images
- native multi-file attachment selection when the host supports `file.open { multiple: true }` (up to the remaining 5-file message limit)
- composer attachment tiles preload image previews before send so optimistic sent messages can show thumbnails immediately
- larger image preview on click
- collapsible conversation sidebar with the preference stored in plugin settings
- Gemini Flash-Lite Latest preferred as the default discovered model when available; saved user selection still wins
- transcript text selection enabled for normal multi-message copy workflows
- pending assistant replies show “Marielle is thinking…” inside the Marielle message instead of in the composer status area; the line is italic/muted and the three dots animate until streaming begins
- model-aware context meter shows current Gemini input tokens against the selected model's reported input-token limit, using Gemini's countTokens API; warning begins at 70% and critical at 85%
- narrow-width layout keeps the chat pane visible even when the persisted sidebar state is collapsed
- compact narrow-width message layout prevents horizontal clipping
- narrow-width sidebar opens as an overlay drawer and closes when the exposed chat area is clicked
- chat typography inherits RemoteHand's configured Interface font and size; code remains monospace
- RemoteHand theme integration
- Vault lock redaction
- Marielle Modules backend host with install/enable/disable/remove flow, permission review, separate-process framed IPC, provider-message transforms, response interception, backend-owned hidden continuation loops, deferred callbacks, typed jobs, native file jobs, module memory/history, live tracing, safe activity indication, and per-reply module/timing metadata
- compact Marielle **M** mark for assistant message avatars, with a chat-bubble icon for the RemoteHand sidebar contribution

## Architecture

~~~text
Marielle identity
      +
optional user instructions
      |
      v
provider-facing request
      |
      v
Gemini adapter
~~~

The plugin panel is sandboxed and performs no direct network requests. The native plugin runtime owns Gemini REST calls.

## Privacy and storage

### Vault-backed private data

The following are stored through RemoteHand Vault:

- Gemini API key
- conversation catalog
- conversation messages/history
- optional user instructions
- saved attachment library metadata
- saved attachment file bytes through encrypted Vault blobs

The plugin never receives the Vault passphrase or core Vault key.

### Plaintext plugin settings

Only non-secret preferences such as the selected Gemini model are stored through `storage.plugin`.

## RemoteHand permissions

v0.3.0 declares:

- `network.connect`
- `vault.secrets.read`
- `vault.secrets.write`
- `vault.documents.read`
- `vault.documents.write`
- `vault.blobs.read`
- `vault.blobs.write`
- `vault.access.request`
- `files.open`
- `clipboard.write`
- `links.open`
- `storage.plugin`

Plugin API remains **v1**.

## Build on Windows

~~~powershell
cd C:\Users\Ringo\remotehand-plugin-marielle-chat
cargo test
powershell.exe -ExecutionPolicy Bypass -File .\scripts\build-windows.ps1
~~~

The build script produces:

~~~text
dist\remotehand-marielle-chat-windows-x86_64
dist\remotehand-marielle-chat-v0.2.1-windows-x86_64.zip
dist\SHA256SUMS.txt
~~~

## Development

See [docs/V0.1.0-SPEC.md](docs/V0.1.0-SPEC.md) for the released v0.1.0 implementation boundary and privacy/storage model.

See [docs/V0.2.0-SPEC.md](docs/V0.2.0-SPEC.md) for the original Marielle Modules / Module API v1 design. Marielle v0.3.0 extends that host with Module API v2, backend-owned turn execution, deferred callbacks, live tracing, and native file jobs.

## Attachment behavior

Marielle Chat stores selected files encrypted in RemoteHand Vault and keeps a reusable saved-attachment library. Messages reference saved attachment IDs, so attaching the same saved file again does not duplicate the stored file bytes.

For Gemini requests, attachment bytes are read from Vault and sent inline with the request. Marielle Chat does not depend on Gemini Files API persistence, so the durable copy remains the encrypted local Vault blob.

Current first-pass attachment scope:

- PNG/JPEG/WebP images
- PDFs
- common text and source-code files
- up to 5 attachments per message
- up to 20 MiB per file
- up to 40 MiB total per message

## Planned later work

After the core chat experience is stable:

- additional providers such as Ollama or OpenAI
- saved prompt/persona profiles
- audio/video attachments
- tool/function calling
- conversation rename/export features
- stop-generation/cancellation


## Compatibility

- Requires RemoteHand **v1.3.7 or newer**.
- Uses RemoteHand Plugin API **v1**.
- Marielle Module API supports **v1 and v2**; v0.3.0 features use API v2.
- Native Marielle Modules are trusted executables, not an OS sandbox; only install modules you trust.
