# Spechy transcription Worker

A small Cloudflare Worker that gives Spechy a free, OpenAI-compatible transcription and cleanup
endpoint on your own Cloudflare account. It forwards to Cloudflare Workers AI: Whisper Large v3
Turbo (the same model Groq serves) for transcription and a small chat model for the cleanup step.
Nothing is stored and nothing is logged except error codes.

The Workers AI free allocation is 10,000 neurons per day (reset 00:00 UTC). Measured:

| What | Cost | Latency |
| :--- | :--- | :--- |
| Whisper Large v3 Turbo | about 47 neurons per audio minute (about 210 minutes a day) | 1.2 to 2.5 s for 5 s audio, 2 to 4.5 s for 15 s, 3.5 to 9.5 s for 60 s |
| Cleanup with Mistral Small 3.1 24B (default) | about 11 neurons per cleanup | 0.5 to 0.9 s |
| Cleanup with Llama 3.1 8B fast | about 2 neurons per cleanup | 0.4 to 0.6 s, but swaps unknown words |

A day with 200 dictations of 15 seconds uses about 2,300 neurons for transcription plus 2,200 for
cleanup, well inside the free allocation.

## API

Every route except `/v1/health` needs `Authorization: Bearer <STT_TOKEN>`.

- `POST /v1/audio/transcriptions`: multipart form like OpenAI, fields `file` (required), `model`
  (`whisper-large-v3-turbo`, `whisper-1`, `@cf/openai/whisper-large-v3-turbo` or `@cf/openai/whisper`),
  `language`, `prompt` (passed on as Whisper's initial prompt), `response_format` (`json`, `text`,
  `verbose_json`, `vtt`). Audio up to `MAX_AUDIO_BYTES` (8 MB, about four minutes of 16 kHz WAV).
- `POST /v1/chat/completions`: OpenAI chat body (`model`, `messages` with text content, `temperature`,
  `max_tokens`, `reasoning_effort` for gpt-oss). Without a model the Worker uses `CHAT_MODEL`.
- `GET /v1/models`: the models both routes accept.
- `GET /v1/health`: `{ "ok": true }`.

Errors use OpenAI's shape `{ "error": { "message", "type", "code" } }`:

| Status | code | Meaning |
| :--- | :--- | :--- |
| 401 | `unauthorized` | token missing or wrong |
| 429 | `daily_quota` | the free daily allocation is used up; `Retry-After` counts down to 00:00 UTC |
| 429 | `rate_limited` | Workers AI rate limit; `Retry-After: 10` |
| 503 | `capacity` | Workers AI out of capacity; `Retry-After: 5` |
| 413 / 415 / 400 | `too_large`, `unsupported_media`, `bad_request`, `model_not_found` | bad input |
| 502 | `upstream` | any other Workers AI failure |
| 503 | `unconfigured` | the `STT_TOKEN` secret is not set |

Once the daily allocation is used up, the Worker answers 429 straight away until the reset (per
isolate, memory only), so a client does not spend requests to find out. Spechy reads `Retry-After`
and skips the Worker until then.

## Set it up on your own account

You need a free Cloudflare account and Node.js. From this folder (wrangler reads `.env` from the
current directory, so always run it here):

```sh
npm install
npx wrangler login
npx wrangler deploy                    # prints https://spechy-stt.<your subdomain>.workers.dev
npx wrangler secret put STT_TOKEN      # paste a long random string, keep it for Spechy
```

In Spechy open Settings > Providers, choose "Cloudflare Worker" (or add it as a fallback), and
enter the Worker URL with `/v1` at the end plus the token. The same URL and token serve the
cleanup step.

## Develop

```sh
npm test            # vitest inside workerd, Workers AI mocked, nothing leaves the machine
npm run typecheck
```

`wrangler dev` reaches the real Workers AI through your account (the AI binding always runs
remotely) and uses your daily allocation.

## Notes

- Cloudflare blocks the default user agent of Python's `urllib` (error 1010); set any other
  `User-Agent` when calling the Worker from a script.
- Gemma 4 and GLM 4.7 are reasoning models on Workers AI and took 8 to 40 s per cleanup; Qwen3 30B
  failed with error 5028. They are not offered.
