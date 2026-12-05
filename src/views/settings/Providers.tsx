// Provider settings: pick where transcription and cleanup run, including your own
// or a local OpenAI-compatible server, plus an ordered chain of fallbacks that take over
// when a provider is rate limited, out of quota, offline or slow. Everything saves the
// moment it changes.
import { Fragment, useEffect, useState } from "react";
import { ArrowDown, ArrowUp, ChevronRight, ExternalLink, Library, PauseCircle, X } from "lucide-react";
import { api, type ChainStatus, type LocalModelFit, type LocalServerStatus, type ModelSource, type PolishProvider, type Providers as ProvidersModel, type SttProvider } from "../../lib/ipc";
import { safeCall } from "../../lib/mock";
import { useStore } from "../../lib/store";
import { Button, IconButton, Listbox, Toggle, type ListboxOption } from "../../components/ui";
import { ModelPicker, type Recommendation } from "../../components/ModelPicker";
import { ModelLibrary } from "../../components/ModelLibrary";
import {
  POLISH_FALLBACK_IDS,
  STT_FALLBACK_IDS,
  activePauses,
  addableFallbacks,
  cleanFallbacks,
  moveItem,
  pauseUntil,
  polishFallbacks,
  polishSections,
  providerName,
  sttFallbacks,
  sttSections,
  type Pause,
} from "../../lib/providerChain";
import { Choice, Group, Row, SecretInput, type ChoiceOption } from "./parts";

const STT_CHOICES: ChoiceOption<SttProvider>[] = [
  { value: "auto", label: "Auto", desc: "Groq when a key is set, otherwise OpenRouter." },
  { value: "groq", label: "Groq", desc: "Free tier, fastest. A key is all it needs." },
  { value: "openrouter", label: "OpenRouter", desc: "Uses your existing key, a bit slower." },
  { value: "custom", label: "Custom server", desc: "Your own or a local machine." },
  { value: "local", label: "Local (on demand)", desc: "Whisper on this PC, started only when needed." },
  { value: "cloudflare", label: "Cloudflare Worker", desc: "Your own Worker on the free Workers AI quota." },
];

const POLISH_CHOICES: ChoiceOption<PolishProvider>[] = [
  { value: "openrouter", label: "OpenRouter", desc: "Widest model choice, cents per month." },
  { value: "groq", label: "Groq", desc: "Free tier covers the cleanup step too." },
  { value: "custom", label: "Custom server", desc: "Your own or a local machine." },
  { value: "cloudflare", label: "Cloudflare Worker", desc: "Same Worker as transcription, free quota." },
];

const OPENROUTER_STT: Recommendation[] = [
  { id: "google/gemini-2.5-flash", note: "Accurate, handles German well" },
  { id: "google/gemini-2.0-flash-001", note: "Cheaper, a little faster" },
];
const OPENROUTER_POLISH: Recommendation[] = [
  { id: "google/gemini-2.5-flash-lite", note: "Default, quick and cheap" },
  { id: "openai/gpt-4.1-mini", note: "Careful with formatting" },
  { id: "anthropic/claude-haiku-4.5", note: "Best at keeping your voice" },
];
const GROQ_STT: Recommendation[] = [
  { id: "whisper-large-v3-turbo", note: "Default, fastest" },
  { id: "whisper-large-v3", note: "Slower, slightly more accurate" },
];
const GROQ_POLISH: Recommendation[] = [
  { id: "qwen/qwen3.8-27b", note: "Default, best cleanup on the free tier" },
  { id: "openai/gpt-oss-120b", note: "Alternative, slower" },
  { id: "openai/gpt-oss-20b", note: "Alternative, misses more capitals" },
];
const CLOUDFLARE_STT: Recommendation[] = [
  { id: "@cf/openai/whisper-large-v3-turbo", note: "Default, same model as Groq" },
];
const CLOUDFLARE_POLISH: Recommendation[] = [
  { id: "@cf/mistralai/mistral-small-3.1-24b-instruct", note: "Default, keeps your words" },
  { id: "@cf/meta/llama-3.1-8b-instruct-fp8-fast", note: "Cheapest, may swap unknown words" },
];

const CLOUDFLARE_README = "https://github.com/R-ACU/spechy/tree/main/server/stt";

const LOCAL_HELP = "Works with LM Studio, Ollama, whisper.cpp server, LocalAI, any OpenAI-compatible API.";

/** Two different APIs: whisper.cpp has its own, everything else speaks OpenAI. */
const CUSTOM_API_CHOICES: ChoiceOption<ProvidersModel["customSttApi"]>[] = [
  { value: "whisper_cpp", label: "whisper.cpp", desc: "The server Spechy can download and start for you." },
  { value: "openai", label: "OpenAI-compatible", desc: "LM Studio, Speaches, LocalAI, your own server." },
];

const IDLE_OPTIONS: ListboxOption[] = [2, 5, 10, 30].map((m) => ({ value: String(m), label: `After ${m} minutes` }));
const SHORT_OPTIONS: ListboxOption[] = [
  { value: "0", label: "Off" },
  ...[3, 5, 8, 12].map((n) => ({ value: String(n), label: `Up to ${n} words` })),
];

const NO_CHAIN: ChainStatus = { blocked: [], localRunning: false, localStartedByChain: false };

/** Ordered stand ins under the main provider: move up, move down, remove, add from a list. */
function Fallbacks({ main, list, allowed, onChange }: { main: string; list: string[]; allowed: readonly string[]; onChange: (next: string[]) => void }) {
  const addable = addableFallbacks(list, main, allowed);
  return (
    <div className="pv-block pv-fallbacks">
      <div className="pv-fb-head">
        <div className="set-row-text">
          <div className="set-row-label">Fallbacks</div>
          <div className="set-row-sub muted">Used in this order when the one above is rate limited, out of quota, offline or too slow.</div>
        </div>
        {addable.length > 0 && (
          <Listbox
            className="pv-fb-add"
            value=""
            placeholder="Add fallback"
            options={addable.map((id) => ({ value: id, label: providerName(id) }))}
            onChange={(id) => onChange([...list, id])}
          />
        )}
      </div>
      {list.length > 0 && (
        <ol className="pv-chain">
          {list.map((id, i) => (
            <li key={id} className="pv-chain-item">
              <span className="pv-chain-num">{i + 1}</span>
              <span className="pv-chain-name">{providerName(id)}</span>
              <span className="pv-chain-actions">
                <IconButton label={`Move ${providerName(id)} up`} disabled={i === 0} onClick={() => onChange(moveItem(list, i, -1))}>
                  <ArrowUp size={15} />
                </IconButton>
                <IconButton label={`Move ${providerName(id)} down`} disabled={i === list.length - 1} onClick={() => onChange(moveItem(list, i, 1))}>
                  <ArrowDown size={15} />
                </IconButton>
                <IconButton label={`Remove ${providerName(id)}`} onClick={() => onChange(list.filter((x) => x !== id))}>
                  <X size={15} />
                </IconButton>
              </span>
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}

/** Quiet line per provider the backend skips right now after a rate limit or an empty daily quota. */
function Pauses({ pauses }: { pauses: Pause[] }) {
  if (!pauses.length) return null;
  return (
    <div className="pv-pauses">
      {pauses.map((b) => (
        <div key={`${b.stage}-${b.provider}`} className="pv-pause">
          <PauseCircle size={14} />
          <span>{providerName(b.provider)} is paused until {pauseUntil(b.untilMs)} (rate limit or daily quota). The next provider in the chain takes over.</span>
        </div>
      ))}
    </div>
  );
}

function SectionHead({ id, role }: { id: string; role: string }) {
  return (
    <div className="pv-head">
      <span>{providerName(id)}</span>
      <span className="pv-head-role">{role}</span>
    </div>
  );
}

export default function Providers() {
  const { settings, update, toast } = useStore();
  const p = settings.providers;
  const [testing, setTesting] = useState<ModelSource | null>(null);
  const [status, setStatus] = useState<Partial<Record<ModelSource, { ok: boolean; message: string }>>>({});
  /** Which part opened the library: "Use" either sets the custom server or the on demand model. */
  const [library, setLibrary] = useState<"custom" | "local" | null>(null);
  const [localModels, setLocalModels] = useState<LocalModelFit[]>([]);
  const [server, setServer] = useState<LocalServerStatus | null>(null);
  const [chain, setChain] = useState<ChainStatus>(NO_CHAIN);
  const [portDraft, setPortDraft] = useState<string | null>(null);

  const patch = (next: Partial<ProvidersModel>) => void update({ providers: { ...p, ...next } });

  const localPick = localModels.find((entry) => entry.recommended) ?? null;
  const sttList = sttFallbacks(p);
  const polishList = polishFallbacks(p);
  const sttParts = sttSections(p);
  const polishParts = polishSections(p);
  const sttHas = (id: string) => sttParts.some((s) => s.id === id);
  // Section titles only once there is more than one provider in the chain, so a setup
  // without fallbacks looks exactly as before.
  const sttHeads = sttList.length > 0;
  const polishHeads = polishList.length > 0;

  // Local library state and the live chain state, loaded once per opening (no polling).
  useEffect(() => {
    void safeCall(() => api.listLocalModels(), "localModels", [] as LocalModelFit[]).then(setLocalModels);
    void safeCall(() => api.localServerStatus(), "localServer", null as LocalServerStatus | null).then(setServer);
    void safeCall(() => api.chainStatus(), "chainStatus", NO_CHAIN).then(setChain);
  }, []);

  const refreshLocal = () => {
    void safeCall(() => api.listLocalModels(), "localModels", localModels).then(setLocalModels);
    void safeCall(() => api.localServerStatus(), "localServer", server).then(setServer);
  };

  /** Apply a library pick: the local whisper.cpp server on the chosen port. */
  const useLocal = (fit: LocalModelFit, port: number) => {
    if (library === "local") {
      patch({ localSttModel: fit.model.id, localSttPort: port });
    } else {
      patch({
        sttProvider: "custom",
        sttFallbacks: cleanFallbacks(p.sttFallbacks, "custom", STT_FALLBACK_IDS),
        customSttApi: "whisper_cpp",
        customSttModel: fit.model.id,
        customSttBaseUrl: `http://127.0.0.1:${port}`,
        customSttApiKey: "",
      });
    }
  };

  const setSttMain = (v: SttProvider) => patch({ sttProvider: v, sttFallbacks: cleanFallbacks(p.sttFallbacks, v, STT_FALLBACK_IDS) });
  const setPolishMain = (v: PolishProvider) => patch({ polishProvider: v, polishFallbacks: cleanFallbacks(p.polishFallbacks, v, POLISH_FALLBACK_IDS) });

  const test = async (provider: ModelSource, key: string) => {
    setTesting(provider);
    try {
      const message = await api.testProvider(provider, key);
      setStatus((s) => ({ ...s, [provider]: { ok: true, message } }));
    } catch (e) {
      setStatus((s) => ({ ...s, [provider]: { ok: false, message: String(e) } }));
      toast({ kind: "error", message: String(e) });
    }
    setTesting(null);
  };

  const keyRow = (provider: ModelSource, value: string, onChange: (v: string) => void, placeholder: string) => {
    const s = status[provider];
    return (
      <>
        <div className="set-key">
          <SecretInput value={value} onChange={(v) => { setStatus((st) => ({ ...st, [provider]: undefined })); onChange(v); }} placeholder={placeholder} />
          <Button variant="secondary" size="sm" disabled={testing === provider} onClick={() => void test(provider, value)}>
            {testing === provider ? "Testing" : "Test"}
          </Button>
        </div>
        {s && <div className={`pv-status ${s.ok ? "ok" : "bad"}`}>{s.message}</div>}
      </>
    );
  };

  const linkRow = (label: string, url: string) => (
    <Button variant="ghost" size="sm" onClick={() => void api.openUrl(url).catch(() => {})}>
      {label}
      <ExternalLink size={14} />
    </Button>
  );

  // ------------------------------------------------------------ Cloudflare Worker

  const cloudflareIntro = (stage: "stt" | "polish") => (
    <div className="pv-block pv-local">
      <div className="pv-local-text">
        <div className="pv-local-title">
          Your Cloudflare Worker
          <span className="mlib-badge">Advanced</span>
        </div>
        <div className="pv-local-sub muted">
          {stage === "stt"
            ? "Whisper Large v3 Turbo on your own Cloudflare account. The free Workers AI quota (10,000 neurons a day, reset at 00:00 UTC) covers about 200 minutes of audio a day."
            : "Uses the same Worker URL and token as transcription and shares its free daily quota."}
        </div>
        <details className="pv-more">
          <summary><ChevronRight size={14} className="pv-more-icon" />How to set it up</summary>
          <ol className="pv-steps">
            <li>Sign in to your own Cloudflare account, the free plan is enough.</li>
            <li>In <code className="pv-code">server/stt</code> of the Spechy repo run <code className="pv-code">npx wrangler deploy</code>.</li>
            <li>Choose a token and store it with <code className="pv-code">npx wrangler secret put STT_TOKEN</code>.</li>
            <li>Paste the Worker URL ending in <code className="pv-code">/v1</code> and the same token below.</li>
          </ol>
        </details>
      </div>
      {linkRow("Guide", CLOUDFLARE_README)}
    </div>
  );

  const cloudflareRows = (stage: "stt" | "polish") => (
    <>
      {cloudflareIntro(stage)}
      <Row label="Worker URL" sub="Everything up to and including /v1.">
        <input
          className="input set-input"
          value={p.cloudflareBaseUrl ?? ""}
          placeholder="https://spechy-stt.<you>.workers.dev/v1"
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => patch({ cloudflareBaseUrl: e.target.value })}
        />
      </Row>
      <Row label="Token" sub="The STT_TOKEN you set on the Worker.">
        {keyRow(stage === "stt" ? "cloudflare_stt" : "cloudflare_polish", p.cloudflareApiKey ?? "", (v) => patch({ cloudflareApiKey: v }), "token")}
      </Row>
      <Row label={stage === "stt" ? "Cloudflare model" : "Cleanup model"}>
        {stage === "stt" ? (
          <ModelPicker
            value={p.cloudflareSttModel ?? ""}
            onChange={(id) => patch({ cloudflareSttModel: id })}
            source="cloudflare_stt"
            recommended={CLOUDFLARE_STT}
            audioOnly
          />
        ) : (
          <ModelPicker
            value={p.cloudflarePolishModel ?? ""}
            onChange={(id) => patch({ cloudflarePolishModel: id })}
            source="cloudflare_polish"
            recommended={CLOUDFLARE_POLISH}
          />
        )}
      </Row>
    </>
  );

  // ------------------------------------------------------------ Local on demand

  const installed = localModels.filter((m) => m.installed);
  const idle = p.localIdleMinutes ?? 2;
  const localModelOptions: ListboxOption[] = [
    { value: "", label: "Best installed", hint: installed.length ? undefined : "none yet" },
    ...installed.map((m) => ({ value: m.model.id, label: m.model.name, hint: m.recommended ? "best fit" : undefined })),
  ];
  if (p.localSttModel && !installed.some((m) => m.model.id === p.localSttModel)) {
    localModelOptions.push({ value: p.localSttModel, label: p.localSttModel, hint: "not installed" });
  }
  const idleOptions = IDLE_OPTIONS.some((o) => o.value === String(idle))
    ? IDLE_OPTIONS
    : [...IDLE_OPTIONS, { value: String(idle), label: `After ${idle} minutes` }];

  const localBlock = () => {
    const missing = !server?.installed ? "server" : installed.length === 0 ? "model" : null;
    const running = chain.localRunning || !!server?.running;
    const badge = missing ? "Not installed" : running ? "Running" : "On demand";
    const text = missing === "server"
      ? "The whisper.cpp server is not on this PC yet. Download it in the library, then one model."
      : missing === "model"
        ? "No model installed yet. Download one in the library."
        : running
          ? chain.localStartedByChain
            ? `Running now, started by Spechy. It stops after ${idle} minutes without a dictation.`
            : `Already running${server?.port ? ` on 127.0.0.1:${server.port}` : ""}. Spechy uses it as it is.`
          : `Spechy starts the whisper.cpp server only when it is its turn and stops it after ${idle} minutes without a dictation.`;
    return (
      <div className="pv-block pv-local">
        <div className="pv-local-text">
          <div className="pv-local-title">
            Local model library
            <span className={`mlib-badge ${missing ? "fit-too_big" : running ? "rec" : "fit-great"}`}>{badge}</span>
          </div>
          <div className="pv-local-sub muted">
            {text}
            {missing && localPick ? ` Best match: ${localPick.model.name}.` : ""}
          </div>
        </div>
        <Button variant="secondary" size="sm" onClick={() => setLibrary("local")}>
          <Library size={14} /> Open library
        </Button>
      </div>
    );
  };

  const commitPort = (raw: string) => {
    const n = Number(raw);
    if (Number.isInteger(n) && n >= 1 && n <= 65535) patch({ localSttPort: n });
    setPortDraft(null);
  };

  const localRows = () => (
    <>
      {localBlock()}
      <Row label="Local model" sub="Best installed picks the strongest model that fits this PC.">
        <Listbox className="pv-listbox" value={p.localSttModel ?? ""} options={localModelOptions} onChange={(v) => patch({ localSttModel: v })} />
      </Row>
      <Row label="Port" sub="Where the on demand server listens on this PC.">
        <input
          className="input pv-port"
          inputMode="numeric"
          value={portDraft ?? String(p.localSttPort ?? 8178)}
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => setPortDraft(e.target.value.replace(/[^0-9]/g, ""))}
          onBlur={(e) => commitPort(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter") commitPort((e.target as HTMLInputElement).value); }}
        />
      </Row>
      <Row label="Stop when idle" sub="Frees memory once you stop dictating. A server you started yourself keeps running.">
        <Listbox className="pv-listbox" value={String(idle)} options={idleOptions} onChange={(v) => patch({ localIdleMinutes: Number(v) })} />
      </Row>
    </>
  );

  // ------------------------------------------------------------ Transcription sections

  const groqStt = () => (
    <>
      <Row label="Groq API key" sub="Stored locally, never sent anywhere else." extra={linkRow("Get a key", "https://console.groq.com/keys")}>
        {keyRow("groq", p.groqApiKey, (v) => patch({ groqApiKey: v }), "gsk_...")}
      </Row>
      <Row label="Groq model">
        <ModelPicker value={p.groqModel} onChange={(id) => patch({ groqModel: id })} source="groq" recommended={GROQ_STT} audioOnly />
      </Row>
    </>
  );

  const openrouterStt = () => (
    <>
      <Row label="OpenRouter API key" sub="Also the stand in when Groq is rate limited." extra={linkRow("Get a key", "https://openrouter.ai/settings/keys")}>
        {keyRow("openrouter", p.openrouterApiKey, (v) => patch({ openrouterApiKey: v }), "sk-or-...")}
      </Row>
      <Row label="OpenRouter model" sub="Needs a model that can take audio.">
        <ModelPicker value={p.openrouterSttModel} onChange={(id) => patch({ openrouterSttModel: id })} source="openrouter" recommended={OPENROUTER_STT} audioOnly />
      </Row>
    </>
  );

  const customStt = () => (
    <>
      <div className="pv-block">
        <Choice
          value={p.customSttApi}
          options={CUSTOM_API_CHOICES}
          onChange={(v) => patch({
            customSttApi: v,
            customSttBaseUrl: v === "whisper_cpp" && !p.customSttBaseUrl.trim() ? "http://127.0.0.1:8178" : p.customSttBaseUrl,
          })}
        />
      </div>

      {p.customSttApi === "whisper_cpp" && (
        <div className="pv-block pv-local">
          <div className="pv-local-text">
            <div className="pv-local-title">
              Local model library
              <span className={`mlib-badge ${server?.running ? "rec" : server?.installed ? "fit-great" : "fit-too_big"}`}>
                {server?.running ? "Running" : server?.installed ? "Ready" : "Not installed"}
              </span>
            </div>
            <div className="pv-local-sub muted">
              {server?.running
                ? `Serving ${server.modelId} on 127.0.0.1:${server.port}.`
                : server?.installed
                  ? "The whisper.cpp server is unpacked. Open the library to start a model."
                  : "Download the whisper.cpp server for this PC, then start a model. 9 MB for the CPU build."}
              {localPick && !server?.running ? ` Best match: ${localPick.model.name}.` : ""}
            </div>
          </div>
          <Button variant="secondary" size="sm" onClick={() => setLibrary("custom")}>
            <Library size={14} /> Open library
          </Button>
        </div>
      )}

      <Row
        label="Server address"
        sub={p.customSttApi === "whisper_cpp"
          ? "Where the local server listens. The library fills this in when it starts a model."
          : LOCAL_HELP}
      >
        <input
          className="input set-input"
          value={p.customSttBaseUrl}
          placeholder={p.customSttApi === "whisper_cpp" ? "http://127.0.0.1:8178" : "http://localhost:8000/v1"}
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => patch({ customSttBaseUrl: e.target.value })}
        />
      </Row>

      {p.customSttApi === "openai" && (
        <Row label="API key" sub="Leave empty when your server needs none.">
          {keyRow("custom_stt", p.customSttApiKey, (v) => patch({ customSttApiKey: v }), "optional")}
        </Row>
      )}

      <Row label="Model" sub={p.customSttApi === "whisper_cpp" ? "The model the local server was started with." : undefined}>
        <ModelPicker value={p.customSttModel} onChange={(id) => patch({ customSttModel: id })} source="custom_stt" placeholder="Pick or type a model" />
      </Row>
    </>
  );

  const sttBody = (id: string) => {
    switch (id) {
      case "groq": return groqStt();
      case "openrouter": return openrouterStt();
      case "custom": return customStt();
      case "cloudflare": return cloudflareRows("stt");
      case "local": return localRows();
      default: return null;
    }
  };

  // ------------------------------------------------------------ Cleanup sections

  const polishBody = (id: string) => {
    switch (id) {
      case "openrouter":
        return (
          <>
            <Row label="OpenRouter API key" extra={linkRow("Get a key", "https://openrouter.ai/settings/keys")}>
              {keyRow("openrouter", p.openrouterApiKey, (v) => patch({ openrouterApiKey: v }), "sk-or-...")}
            </Row>
            <Row label="Cleanup model">
              <ModelPicker value={p.polishModel} onChange={(m) => patch({ polishModel: m })} source="openrouter" recommended={OPENROUTER_POLISH} />
            </Row>
          </>
        );
      case "groq":
        return (
          <>
            <Row label="Groq API key" extra={linkRow("Get a key", "https://console.groq.com/keys")}>
              {keyRow("groq", p.groqApiKey, (v) => patch({ groqApiKey: v }), "gsk_...")}
            </Row>
            <Row label="Cleanup model">
              <ModelPicker value={p.groqPolishModel} onChange={(m) => patch({ groqPolishModel: m })} source="groq" recommended={GROQ_POLISH} />
            </Row>
          </>
        );
      case "custom":
        return (
          <>
            <Row label="Server address" sub={LOCAL_HELP}>
              <input
                className="input set-input"
                value={p.customPolishBaseUrl}
                placeholder="http://localhost:11434/v1"
                spellCheck={false}
                autoComplete="off"
                onChange={(e) => patch({ customPolishBaseUrl: e.target.value })}
              />
            </Row>
            <Row label="API key" sub="Leave empty when your server needs none.">
              {keyRow("custom_polish", p.customPolishApiKey, (v) => patch({ customPolishApiKey: v }), "optional")}
            </Row>
            <Row label="Model">
              <ModelPicker value={p.customPolishModel} onChange={(m) => patch({ customPolishModel: m })} source="custom_polish" placeholder="Pick or type a model" />
            </Row>
          </>
        );
      case "cloudflare":
        return cloudflareRows("polish");
      default:
        return null;
    }
  };

  const minWords = p.polishMinWords ?? 0;
  const shortOptions = SHORT_OPTIONS.some((o) => o.value === String(minWords))
    ? SHORT_OPTIONS
    : [...SHORT_OPTIONS, { value: String(minWords), label: `Up to ${minWords} words` }];

  return (
    <>
      <Group label="Transcription">
        <div className="pv-block">
          <Choice className="pv-choice-3" value={p.sttProvider} options={STT_CHOICES} onChange={setSttMain} />
        </div>

        <Fallbacks main={p.sttProvider} list={sttList} allowed={STT_FALLBACK_IDS} onChange={(next) => patch({ sttFallbacks: next })} />
        <Pauses pauses={activePauses(chain, "stt")} />

        {!sttHas("custom") && !sttHas("local") && (
          <div className="pv-hint">
            <span>Prefer to keep audio on this PC? The local model library recommends whisper.cpp models for your hardware.</span>
            <Button variant="secondary" size="sm" onClick={() => setLibrary("custom")}>
              <Library size={14} /> Browse local models
            </Button>
          </div>
        )}

        {sttParts.map((s) => (
          <Fragment key={s.id}>
            {sttHeads && <SectionHead id={s.id} role={s.role} />}
            {sttBody(s.id)}
          </Fragment>
        ))}
      </Group>

      <Group label="Cleanup">
        <Row label="Clean up the transcript" sub="Punctuation, capitalization, filler words, your style rules.">
          <Toggle on={p.polishEnabled} onChange={(v) => patch({ polishEnabled: v })} />
        </Row>

        {p.polishEnabled && (
          <>
            <Row label="Skip cleanup for short dictations" sub="Saves requests. Short dictations still get your dictionary and snippets.">
              <Listbox className="pv-listbox" value={String(minWords)} options={shortOptions} onChange={(v) => patch({ polishMinWords: Number(v) })} />
            </Row>

            <div className="pv-block">
              <Choice value={p.polishProvider} options={POLISH_CHOICES} onChange={setPolishMain} />
            </div>

            <Fallbacks main={p.polishProvider} list={polishList} allowed={POLISH_FALLBACK_IDS} onChange={(next) => patch({ polishFallbacks: next })} />
            <Pauses pauses={activePauses(chain, "polish")} />

            {polishParts.map((s) => (
              <Fragment key={s.id}>
                {polishHeads && <SectionHead id={s.id} role={s.role} />}
                {polishBody(s.id)}
              </Fragment>
            ))}
          </>
        )}
      </Group>

      <div className="set-note">
        <span>Groq's free tier needs no credit, just a key: console.groq.com/keys</span>
        <Button variant="secondary" size="sm" onClick={() => void api.openUrl("https://console.groq.com/keys").catch(() => {})}>
          Open
        </Button>
      </div>

      {library && <ModelLibrary onClose={() => { setLibrary(null); refreshLocal(); }} onUse={useLocal} />}
    </>
  );
}
