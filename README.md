<p align="center">
  <img src="src-tauri/icons/icon.png" width="88" alt="Spechy logo">
</p>
<h1 align="center">Spechy</h1>
<p align="center"><strong>Speak naturally. Keep your flow.</strong><br>Open-source voice dictation for Windows, with your choice of AI.</p>

<p align="center">
  <a href="https://github.com/R-ACU/spechy/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/R-ACU/spechy?style=flat-square&color=8b6bd9"></a>
  <a href="https://github.com/R-ACU/spechy/actions/workflows/build.yml"><img alt="Windows checks" src="https://github.com/R-ACU/spechy/actions/workflows/build.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="Code license: MIT" src="https://img.shields.io/badge/code-MIT-292824?style=flat-square"></a>
  <img alt="Windows 10 and 11, x64" src="https://img.shields.io/badge/Windows-10%20%2F%2011%20%C2%B7%20x64-292824?style=flat-square">
</p>

<p align="center">
  <a href="https://github.com/R-ACU/spechy/releases/latest/download/Spechy-Setup.exe"><strong>Download for Windows</strong></a>
  &nbsp;&nbsp;/&nbsp;&nbsp;
  <a href="#get-started">Get started</a>
  &nbsp;&nbsp;/&nbsp;&nbsp;
  <a href="#build-it-yourself">Build from source</a>
  &nbsp;&nbsp;/&nbsp;&nbsp;
  <a href="https://github.com/R-ACU/spechy/issues">Report an issue</a>
</p>

<picture>
  <source srcset="assets/readme/tour.webp" type="image/webp">
  <img src="assets/readme/tour.gif" alt="A walk through Spechy: Home, Insights, Dictionary, Snippets, Style, Games with leaderboard and shop, Settings and Help" width="100%">
</picture>

<p align="center"><sub>Every tab in 36 seconds, in the animated ASCII theme. Real interface, demonstration data.</sub></p>

## From a thought to finished text

Hold **Ctrl + Win**, say what you mean, and release. Spechy transcribes your voice, cleans up the text and inserts it into the app you were using: emails, documents, chat messages, code reviews and prompts.

**No Spechy account. No Spechy subscription. Your provider, your models.** Cloud providers may charge for API usage; local processing runs on your own server.

## What you can do

| | |
| :--- | :--- |
| **Dictate anywhere** | Push-to-talk, hands-free recording, voice commands for selected text and Prompt forge for AI chats. A small native pill shows what Spechy is doing. |
| **Make it sound like you** | Dictionary corrections, reusable snippets and a writing style for each app. |
| **Choose your AI** | Groq, OpenRouter or any OpenAI-compatible server, including fully local Whisper. |
| **Keep useful work** | Searchable history, usage insights and a shortcut to paste your last dictation again. |
| **Make it yours** | Light, dark, Halftone and animated ASCII themes, your own shortcuts and microphone. |
| **Take a break** | Pixel Tower, Comet Keeper and Voice Snake, with coins, a shop and an optional leaderboard. |

## Get started

1. **Install.** Download [Spechy-Setup.exe](https://github.com/R-ACU/spechy/releases/latest/download/Spechy-Setup.exe) and run it on Windows 10 or 11, x64.
2. **Connect a provider.** Add your own Groq or OpenRouter key in onboarding, or configure a custom server. Choose a microphone and test your setup.
3. **Speak.** Focus a text field, hold **Ctrl + Win**, speak, then release.

The installer is currently unsigned. Windows may display an unknown-publisher warning. Download only from the releases linked in this repository; each release includes a SHA-256 checksum.

### Your shortcuts

| Action | Default shortcut |
| :--- | :--- |
| Push to talk | <kbd>Ctrl</kbd> + <kbd>Win</kbd> |
| Start / stop hands-free | <kbd>Ctrl</kbd> + <kbd>Win</kbd> + <kbd>Space</kbd> |
| Voice command for selected text | <kbd>Ctrl</kbd> + <kbd>Win</kbd> + <kbd>Shift</kbd> |
| Prompt forge | <kbd>Ctrl</kbd> + <kbd>Win</kbd> + <kbd>Alt</kbd> |
| Paste last dictation | <kbd>Shift</kbd> + <kbd>Alt</kbd> + <kbd>Z</kbd> |
| Cancel recording | <kbd>Esc</kbd> |

Change them in **Settings > General > Shortcuts**.

## Your models. Your setup.

| Step | Hosted providers | Custom endpoint |
| :--- | :--- | :--- |
| Transcription | Groq Whisper or audio-capable OpenRouter models | OpenAI-compatible `/audio/transcriptions`, or whisper.cpp's `/inference` |
| Text cleanup | Groq or OpenRouter chat models | OpenAI-compatible `/chat/completions` |

For fully local processing, configure local servers for **both** transcription and cleanup. The built-in **local model library** scores six Whisper models against your PC, downloads the verified model and a matching whisper.cpp server, and starts it for you.

<details>
<summary><strong>How the local model library works</strong></summary>

1. It reads RAM, CPU cores and dedicated VRAM from Windows and says for every model whether it **runs great**, **runs well**, **just fits** or is **too large**.
2. It downloads the GGML file from a pinned whisper.cpp revision and checks the published SHA-256.
3. It downloads the matching whisper.cpp server: the CUDA build on NVIDIA cards, the CPU build everywhere else.
4. **Use this model** starts the server on `http://127.0.0.1:8178` and points the custom provider at it.

</details>

### What stays local

Settings, history, dictionary and snippets live in `%APPDATA%\com.remo.spechy`. API keys stay in local settings and are excluded from data exports. Cloud transcription sends audio to the provider you picked; cloud cleanup sends text. Spechy does not run an inference backend of its own.

## Updates

The bell in the title bar shows a **1** when an update is ready. **Help > Updates > Update now** downloads and verifies it inside the app, installs it in the background and restarts. Settings and history are kept.

## Build it yourself

You need Windows, Node.js, Rust and the Microsoft C++ build tools with a Windows SDK.

```powershell
git clone https://github.com/R-ACU/spechy.git
cd spechy
npm ci
npm run tauri dev
```

<details>
<summary><strong>Checks, installer and project layout</strong></summary>

```powershell
npx tsc --noEmit -p .
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib
npm run tauri build
```

```text
src/                     React + TypeScript interface
src-tauri/src/           Rust desktop application
  hotkey.rs              Global shortcut handling
  audio.rs               Microphone capture
  pipeline.rs            Dictation state machine
  stt.rs / polish.rs     Transcription and text cleanup
  paste.rs / pill.rs     Text insertion and native recording UI
```

</details>

## Contributing

Bug reports, reproducible fixes and focused pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first.

## License and credits

Spechy source code is available under the [MIT License](LICENSE). Dependencies and third-party assets keep their own licenses; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Spechy is an independent project and is not affiliated with Wispr Flow, Groq or OpenRouter.
