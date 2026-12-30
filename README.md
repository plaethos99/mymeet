# MyMeeting

A desktop meeting assistant for Windows (Tauri + Rust + Next.js). It records your meetings, transcribes them live, helps you answer questions while the meeting is still going, and writes a summary when it ends.

## Features

- **Live transcript.** Microphone and computer audio together, transcribed on your PC (TinyASR, Parakeet or Whisper) or in the cloud (Groq Whisper).
- **Meeting brief.** Your name, agenda, what you're working on and how far along it is. Every answer uses it.
- **Name alert.** A sound and a highlight when someone says your name. Nothing is generated until you ask.
- **Answer button (Alt+R).** A reply to the latest question aimed at you, written from the conversation and your brief. Listening never stops; press again to answer the newest point.
- **Summary when the meeting ends.** By agenda item, with decisions, action items, a "For you" section and charts. Save it as Markdown or HTML, or print it to PDF.
- **Your choice of models.** An ordered chain where each model backs up the one before: Claude Haiku 5.5 and GPT-6 Luna via OpenRouter, then DeepSeek's own API.

## Privacy

MyMeeting sends no usage data and has no auto-update. Meetings, recordings, settings and API keys stay on your computer. Only the audio you send to Groq and the text you send to your chosen AI providers leave it.

## Build and run (Windows)

Requirements: Rust (stable), Node.js 20+, Visual Studio Build Tools with the C++ workload, and libclang 18. Newer LLVM releases are too new for the Whisper bindings.

```powershell
cd frontend
npx pnpm@10 install --frozen-lockfile
$env:LIBCLANG_PATH = "<path to libclang 18>"
$env:TAURI_GPU_FEATURE = "none"   # CPU build; use "vulkan" or "cuda" with the matching SDK
npx pnpm@10 run tauri:dev
```

## Setup in the app

1. **Settings → Transcription:** TinyASR (offline, English) is included and on by default. You can switch to Parakeet or Whisper (offline, downloaded on request) or Groq Whisper (paste your Groq key).
2. **Settings → Live Assist & Summary:** paste your OpenRouter and DeepSeek keys and set the model order.
3. **Home screen → Brief:** fill in your name, agenda and status before the meeting.

## License

MIT. See [LICENSE.md](LICENSE.md).
