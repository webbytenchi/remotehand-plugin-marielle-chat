# RemoteHand Marielle Chat

Marielle Chat is a planned RemoteHand-native AI assistant plugin.

Repository: `webbytenchi/remotehand-plugin-marielle-chat`

## Status

Idea/design stage. Implementation should begin only after the RemoteHand Vault architecture and secure credential-storage path are ready.

## Core Design

- **Marielle identity first.** Marielle's default personality and behavior live in a reusable Marielle system prompt.
- **Gemini first provider.** Gemini is the initial backend/provider, but Marielle must not be architecturally tied to Gemini.
- **Layered instructions.** User-editable optional instructions are layered on top of the default Marielle system prompt.
- **Vault-backed credentials.** The Gemini API key is stored through RemoteHand Vault; plugins must not own or expose the Vault master key.
- **Local conversation history.** Chats are retained locally under a clearly defined privacy/storage model.
- **Model selector.** Users can choose among supported Gemini models.
- **Streaming responses.** Responses should render progressively as they arrive.
- **Markdown and code rendering.** Chat output should support readable Markdown and code blocks.

## Architecture Direction

Keep Marielle's identity/personality separate from the provider implementation:

```text
Marielle identity / system prompt
            |
            v
   provider abstraction
            |
            v
      Gemini adapter
```

This separation should allow future provider adapters such as Ollama, OpenAI, or others without changing Marielle's identity.

## Possible Later Features

- Saved prompt/persona profiles such as Default, Coding, Sysadmin, and Research.
- Additional providers through the same provider abstraction.
- More advanced conversation organization and export features after the core chat experience is stable.

## Dependency Order

1. Design and implement RemoteHand Vault in the main `webbytenchi/remotehand` repository.
2. Use Vault for secure Gemini credential storage.
3. Build Marielle Chat on top of that foundation.

The Browser plugin is not a dependency and is currently off the active RemoteHand roadmap.
