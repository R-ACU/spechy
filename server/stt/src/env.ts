export interface Env {
  /** Workers AI binding (Whisper and the chat models). */
  AI: Ai;
  /** Secret. Bearer token every request must carry. Without it the Worker answers 503. */
  STT_TOKEN?: string;
  /** Largest accepted audio upload in bytes. Default in index.ts. */
  MAX_AUDIO_BYTES?: string;
  /** Chat model used when a request names none. Default in models.ts. */
  CHAT_MODEL?: string;
}
