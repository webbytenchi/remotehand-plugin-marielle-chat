# RemoteHand Marielle Chat

Marielle Chat is a RemoteHand-native AI assistant plugin.

Repository: `webbytenchi/remotehand-plugin-marielle-chat`

## Status

**v0.1.0 foundation is now under active implementation on top of the RemoteHand v1.3.x Vault and Plugin API v1 runtime.**

The first provider is Gemini, but Marielle's identity is deliberately independent from Gemini so additional providers can be added later without redefining Marielle.

## v0.1.0 scope

- built-in Marielle identity: “You are Marielle, a warm and helpful AI companion.”
- optional user-editable instructions layered on top of the Marielle identity
- Gemini as the first provider
- Gemini API key stored in RemoteHand Vault
- dynamic Gemini model discovery and model selector
- streamed Gemini responses
- encrypted local conversation history in RemoteHand Vault
- Markdown and code rendering
- RemoteHand theme integration
- Vault lock redaction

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

The plugin never receives the Vault passphrase or core Vault key.

### Plaintext plugin settings

Only non-secret preferences such as the selected Gemini model are stored through `storage.plugin`.

## RemoteHand permissions

v0.1.0 declares:

- `network.connect`
- `vault.secrets.read`
- `vault.secrets.write`
- `vault.documents.read`
- `vault.documents.write`
- `vault.access.request`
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
dist\remotehand-marielle-chat-v0.1.0-windows-x86_64.zip
dist\SHA256SUMS.txt
~~~

## Development

Current foundation branch:

~~~text
emma-marielle-v0.1.0-foundation
~~~

See [docs/V0.1.0-SPEC.md](docs/V0.1.0-SPEC.md) for the approved implementation boundary and privacy/storage model.

## Planned later work

After the core chat experience is stable:

- additional providers such as Ollama or OpenAI
- saved prompt/persona profiles
- attachments and multimodal chat
- tool/function calling
- conversation rename/export features
- stop-generation/cancellation
