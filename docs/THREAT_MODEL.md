# Threat model

> First draft, written in Phase 0. Phase 4 rewrites it, adds a test for every
> claim that can have one, and states plainly what the tests don't prove. Until
> then, nothing below is enforced by more than the code as it stands.

## What dolm protects

**The text.** The source a person pastes or opens, and the translation of it.
Those are the assets. Everything else (model files, settings, the manifest) is
public or replaceable.

## The promise

When dolm translates a text, that text and its translation:

1. never leave the machine over the network,
2. never land on disk in plaintext, unless the user saves them on purpose,
3. never appear in a log,
4. reach a model whose file was checked against a pinned hash first.

## Who it's against

| Adversary | Example | In scope? |
| --- | --- | --- |
| A network observer or a remote service | A cloud translation API, telemetry, an update check | Yes. dolm makes no network connections at all. |
| Another local program talking to dolm | A browser tab hitting `localhost:11434` | Yes. dolm opens no port. |
| Someone who reads the disk later | A lost laptop, a backup, a forensic copy | Yes, for files dolm writes. See "Out of scope" for the OS's own files. |
| A tampered model file | A GGUF from an unknown upload, or a corrupted download | Yes, as far as the hash check reaches. |
| User text that tries to steer the model | A document containing `<end_of_turn>` and new instructions | Yes. Prompts are built from parts, so user text can't become a control token. |
| Malware on the same machine, or an administrator | A keylogger, a debugger attached to dolm | No. Whoever controls the OS can read dolm's memory. |

## Out of scope, named on purpose

- **A compromised operating system.** Malware or an admin can read process
  memory, the clipboard and the screen.
- **Swap and hibernation files.** The OS may write dolm's memory to disk. Full
  disk encryption (BitLocker on the reference machine) is the defence, and it's
  the user's to switch on.
- **GPU memory after dolm exits.** Drivers don't promise to clear VRAM between
  processes. Phase 4 looks at whether dolm can clear its own buffers.
- **The clipboard.** Text copied out of dolm is in the OS clipboard and its
  history. Phase 4 adds an optional auto-clear.
- **The model's output quality.** A wrong translation isn't a confidentiality
  failure, but it can still hurt. Phase 1 measures it; it doesn't fit here.

## Where Phase 0 stands

| Promise | Status after Phase 0 |
| --- | --- |
| No network | True by construction: no networking dependency, llama.cpp in-process, no update check. Not yet tested. |
| No plaintext on disk | The CLI writes nothing but the verification stamps, which contain hashes. Not yet tested. |
| No plaintext in logs | `SecretText` hides its content from `Debug` and has no `Display`. llama.cpp's own logs are off by default. Not yet tested. |
| Verified model | `dolm models import` and the load-time stamp check. Tested in `dolm-models` and the CLI tests. |
| No prompt injection through control tokens | Part-wise tokenization. Tested against a real GGUF vocabulary, and checked by hand on both real models: neither followed the injected instruction. TranslateGemma did stop early after the spelled-out `<end_of_turn>` and dropped the rest of the text. Phase 2 masks such strings. |
