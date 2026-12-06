// Settings > Providers in three tabs. Accounts: one tile per provider with its status,
// below only the fields of the chosen one. Fallback: both chains (transcription, cleanup)
// stacked, main provider plus ordered fallbacks, each row with its model; only providers
// that are set up can be picked. Cleanup: the cleanup level (CleanupLevel.tsx) and the
// short-dictation skip. Everything saves the moment it changes.
// Design: _dev/mockups/providers-v2 (variant A) with the Cloudflare steps of providers-v3
// (variant 1); tabs, Fallback and Cleanup from _dev/mockups/cleanup-levels (variant 3).
import { useEffect, useRef, useState, type ReactNode } from "react";
import { ArrowRight, AudioLines, ChevronDown, ChevronUp, CircleCheck, CircleHelp, Copy, ExternalLink, Library, PauseCircle, Play, Plus, Sparkles, Square, X } from "lucide-react";
import { api, type ChainStatus, type LocalModelFit, type LocalServerStatus, type PolishProvider, type Providers as ProvidersModel, type SttProvider } from "../../lib/ipc";
import { safeCall } from "../../lib/mock";
import { useStore } from "../../lib/store";
import { Button, IconButton, Listbox, Menu, Tabs, type ListboxOption } from "../../components/ui";
import { CleanupLevel } from "./CleanupLevel";
import { ModelPicker, type Recommendation } from "../../components/ModelPicker";
import { ModelLibrary } from "../../components/ModelLibrary";
import { ProviderLogo } from "../../components/ProviderLogo";
import {
  POLISH_FALLBACK_IDS,
  STT_FALLBACK_IDS,
  activePauses,
  cleanFallbacks,
  cloudflareReady,
  pauseUntil,
  polishFallbacks,
  providerName,
  sttFallbacks,
  type Pause,
} from "../../lib/providerChain";
import { SecretInput } from "./parts";
import { loopbackPort, reachSummary, startAdvice, type Reach } from "../../lib/serverReach";
import { useSlidingIndicator } from "../../lib/slidingIndicator";

type Prov = "groq" | "openrouter" | "cloudflare" | "custom" | "local";
type Stage = "stt" | "polish";
type Tab = "accounts" | "fallback" | "cleanup";

const PROVIDERS: Prov[] = ["groq", "openrouter", "cloudflare", "custom", "local"];
const TABS: { id: Tab; label: string }[] = [{ id: "accounts", label: "Accounts" }, { id: "fallback", label: "Fallback" }, { id: "cleanup", label: "Cleanup" }];

const GROQ_KEYS = "https://console.groq.com/keys";
const OPENROUTER_KEYS = "https://openrouter.ai/settings/keys";
const CF_SIGNUP = "https://dash.cloudflare.com/sign-up";
const CF_WORKERS_AI = "https://dash.cloudflare.com/?to=/:account/ai/workers-ai";
const CF_TOKENS = "https://dash.cloudflare.com/profile/api-tokens";

const OPENROUTER_STT: Recommendation[] = [
  { id: "google/gemini-2.5-flash", note: "Default" },
  { id: "google/gemini-2.0-flash-001", note: "Cheaper" },
];
const OPENROUTER_POLISH: Recommendation[] = [
  { id: "google/gemini-2.5-flash-lite", note: "Default" },
  { id: "openai/gpt-4.1-mini", note: "Careful formatting" },
  { id: "anthropic/claude-haiku-4.5", note: "Keeps your voice" },
];
const GROQ_STT: Recommendation[] = [
  { id: "whisper-large-v3-turbo", note: "Default" },
  { id: "whisper-large-v3", note: "More accurate" },
];
const GROQ_POLISH: Recommendation[] = [
  { id: "qwen/qwen3.8-27b", note: "Default" },
  { id: "openai/gpt-oss-120b", note: "Slower" },
  { id: "openai/gpt-oss-20b", note: "Misses capitals" },
];
const CLOUDFLARE_STT: Recommendation[] = [{ id: "@cf/openai/whisper-large-v3-turbo", note: "Default" }];
const CLOUDFLARE_POLISH: Recommendation[] = [
  { id: "@cf/mistralai/mistral-small-3.1-24b-instruct", note: "Default" },
  { id: "@cf/meta/llama-3.1-8b-instruct-fp8-fast", note: "Cheapest" },
];

const API_OPTIONS: ListboxOption[] = [
  { value: "whisper_cpp", label: "whisper.cpp" },
  { value: "openai", label: "OpenAI compatible" },
];
const IDLE_OPTIONS: ListboxOption[] = [2, 5, 10, 30].map((m) => ({ value: String(m), label: `After ${m} minutes` }));
const SHORT_OPTIONS: ListboxOption[] = [
  { value: "0", label: "Off" },
  ...[3, 5, 8, 12].map((n) => ({ value: String(n), label: `Up to ${n} words` })),
];
const NO_CHAIN: ChainStatus = { blocked: [], localRunning: false, localStartedByChain: false };

const set = (v: string | undefined) => !!v?.trim();
const open = (url: string) => void api.openUrl(url).catch(() => {});

/** Status line of a provider tile; the dot class is the look. */
type TileState = { text: string; dot: "on" | "off" | "idle" | "none" };

/** Label row of the accounts card: label (plus a link) and a sub line on the left, the control on the right. */
function Row({ label, extra, sub, children }: { label: ReactNode; extra?: ReactNode; sub?: ReactNode; children: ReactNode }) {
  return (
    <div className="pv2-row">
      <div className="pv2-row-text">
        <div className="pv2-row-label">{label}{extra}</div>
        {sub && <div className="pv2-row-sub">{sub}</div>}
      </div>
      <div className="pv2-row-ctl">{children}</div>
    </div>
  );
}

function LinkButton({ children, onClick, hint = false }: { children: ReactNode; onClick: () => void; hint?: boolean }) {
  return <button type="button" className={`pv2-link ${hint ? "hint" : ""}`} onClick={onClick}>{children}</button>;
}

const External = ({ label, url }: { label: string; url: string }) => (
  <LinkButton onClick={() => open(url)}>{label}<ExternalLink size={13} /></LinkButton>
);

/** Quiet line per provider the backend skips right now after a rate limit or an empty daily quota. */
function Pauses({ pauses }: { pauses: Pause[] }) {
  if (!pauses.length) return null;
  return (
    <div className="pv2-pauses">
      {pauses.map((b) => (
        <div key={`${b.stage}-${b.provider}`} className="pv2-pause">
          <PauseCircle size={14} />
          <span>{providerName(b.provider)} is paused until {pauseUntil(b.untilMs)}. The next one takes over.</span>
        </div>
      ))}
    </div>
  );
}

// ------------------------------------------------------------ Cloudflare: steps with small sketches of the dashboard

function SketchBar({ url }: { url: string }) {
  return <div className="sk-bar"><span /><span /><span /><i>{url}</i></div>;
}

const STEPS: { title: string; link: string; url: string; sketch: ReactNode }[] = [
  {
    title: "Free account",
    link: "Sign up",
    url: CF_SIGNUP,
    sketch: (
      <div className="sk"><SketchBar url="dash.cloudflare.com/sign-up" /><div className="sk-body">
        <div className="sk-h">Create an account</div><div className="sk-in" /><div className="sk-in" />
        <div className="sk-mark sk-btn">Sign up</div></div></div>
    ),
  },
  {
    title: "Account ID",
    link: "Workers AI",
    url: CF_WORKERS_AI,
    sketch: (
      <div className="sk"><SketchBar url="dash.cloudflare.com/ai/workers-ai" /><div className="sk-body">
        <div className="sk-h">Workers AI</div><div className="sk-row"><span>Use REST API</span><span>Docs</span></div>
        <div className="sk-mark"><span>Account ID</span><span className="sk-mono">4b9e...2a68</span><Copy size={10} /></div></div></div>
    ),
  },
  {
    title: "API token",
    link: "API tokens",
    url: CF_TOKENS,
    sketch: (
      <div className="sk"><SketchBar url="dash.cloudflare.com/profile/api-tokens" /><div className="sk-body">
        <div className="sk-h">API Tokens</div><div className="sk-row"><span>Edit Workers</span><span>Use template</span></div>
        <div className="sk-mark"><span>Workers AI</span><span className="sk-pill">Use template</span></div></div></div>
    ),
  },
];

function CloudflareSteps({ done }: { done: boolean }) {
  return (
    <div className="pv2-steps">
      {STEPS.map((s, i) => (
        <div key={s.title} className="pv2-step">
          {s.sketch}
          <div className="pv2-step-title">
            {done ? <span className="pv2-step-n done"><CircleCheck size={12} /></span> : <span className="pv2-step-n">{i + 1}</span>}
            {s.title}
            <span className="pv2-sp" />
            <External label={s.link} url={s.url} />
          </div>
        </div>
      ))}
    </div>
  );
}

// ------------------------------------------------------------ page

export default function Providers() {
  const { settings, update, navigate } = useStore();
  const p = settings.providers;
  const [tab, setTabState] = useState<Tab>("accounts");
  /** Side the new tab's content comes in from; null on the first render, so opening the page does not slide. */
  const [enterFrom, setEnterFrom] = useState<"left" | "right" | null>(null);
  const setTab = (next: Tab) => {
    if (next === tab) return;
    const at = (t: Tab) => TABS.findIndex((x) => x.id === t);
    setEnterFrom(at(next) > at(tab) ? "right" : "left");
    setTabState(next);
  };
  const tabBar = useRef<HTMLDivElement>(null);
  const tabMark = useRef<HTMLDivElement>(null);
  useSlidingIndicator(tabBar, tabMark, ".tab.active", tab);
  const [sel, setSel] = useState<Prov>(() => (PROVIDERS.includes(p.sttProvider as Prov) ? (p.sttProvider as Prov) : "groq"));
  const [customStage, setCustomStage] = useState<Stage>("stt");
  const [stepsOpen, setStepsOpen] = useState(false);
  const [testing, setTesting] = useState<string | null>(null);
  const [status, setStatus] = useState<Record<string, { ok: boolean; message: string } | undefined>>({});
  /** Which part opened the library: "Use" either sets the custom server or the on demand model. */
  const [library, setLibrary] = useState<"custom" | "local" | null>(null);
  const [localModels, setLocalModels] = useState<LocalModelFit[]>([]);
  const [server, setServer] = useState<LocalServerStatus | null>(null);
  const [chain, setChain] = useState<ChainStatus>(NO_CHAIN);
  const [portDraft, setPortDraft] = useState<string | null>(null);
  const [adding, setAdding] = useState<Stage | null>(null);
  /** Probe result per server address (trimmed). Checked on opening, after typing and after Start, Stop or Test; never polled. */
  const [reach, setReach] = useState<Record<string, Reach>>({});
  const [serverBusy, setServerBusy] = useState<"start" | "stop" | null>(null);
  const [serverError, setServerError] = useState("");
  const addAnchor = { stt: useRef<HTMLSpanElement>(null), polish: useRef<HTMLSpanElement>(null) };

  const patch = (next: Partial<ProvidersModel>) => void update({ providers: { ...p, ...next } });

  // Local library state and the live chain state, loaded once per opening (no polling).
  useEffect(() => {
    void safeCall(() => api.listLocalModels(), "localModels", [] as LocalModelFit[]).then(setLocalModels);
    void safeCall(() => api.localServerStatus(), "localServer", null as LocalServerStatus | null).then(setServer);
    void safeCall(() => api.chainStatus(), "chainStatus", NO_CHAIN).then(setChain);
  }, []);

  const probe = (url: string, recheck = false) => {
    const u = url.trim();
    if (!u) return;
    setReach((r) => (r[u] && !recheck ? r : { ...r, [u]: "checking" }));
    void safeCall(() => api.probeServer(u), `probe ${u}`, false).then((ok) => setReach((r) => ({ ...r, [u]: ok ? "up" : "down" })));
  };
  const reachOf = (url: string): Reach => reach[url.trim()] ?? "checking";

  // Custom server addresses: check at once on opening, then shortly after typing stops.
  const firstProbe = useRef(true);
  useEffect(() => {
    const run = () => { probe(p.customSttBaseUrl); probe(p.customPolishBaseUrl); };
    if (firstProbe.current) { firstProbe.current = false; run(); return; }
    const timer = setTimeout(run, 600);
    return () => clearTimeout(timer);
  }, [p.customSttBaseUrl, p.customPolishBaseUrl]);

  const refreshLocal = () => {
    void safeCall(() => api.listLocalModels(), "localModels", localModels).then(setLocalModels);
    void safeCall(() => api.localServerStatus(), "localServer", server).then(setServer);
  };

  const installed = localModels.filter((m) => m.installed);
  const localReady = !!server?.installed && installed.length > 0;

  /** Set up at all (the tile says Connected). */
  const ready = (id: string) => {
    switch (id) {
      case "groq": return set(p.groqApiKey);
      case "openrouter": return set(p.openrouterApiKey);
      case "cloudflare": return cloudflareReady(p);
      case "custom": return set(p.customSttBaseUrl) || set(p.customPolishBaseUrl);
      case "local": return localReady;
      default: return false;
    }
  };
  /** Can take this stage. */
  const readyFor = (id: string, stage: Stage) => {
    if (id === "custom") return set(stage === "stt" ? p.customSttBaseUrl : p.customPolishBaseUrl);
    if (id === "local") return stage === "stt" && localReady;
    return ready(id);
  };

  const sttChain = [p.sttProvider as string, ...sttFallbacks(p)];
  const polishChain = [p.polishProvider as string, ...polishFallbacks(p)];
  const autoMain = set(p.groqApiKey) ? "groq" : "openrouter";
  const roleIn = (list: string[], id: string) => {
    const i = list.findIndex((x) => x === id || (x === "auto" && id === autoMain));
    return i < 0 ? null : i === 0 ? "Main" : `Fallback ${i}`;
  };

  const usage = (id: Prov) => {
    if (!ready(id)) return "Once connected, add it under Fallback.";
    const stt = roleIn(sttChain, id);
    const polish = roleIn(polishChain, id);
    if (stt && stt === polish) return `${stt} for transcription and cleanup`;
    if (stt && polish) return `${stt} for transcription, ${polish.toLowerCase()} for cleanup`;
    if (stt) return `${stt} for transcription`;
    if (polish) return `${polish} for cleanup`;
    return "Not used yet. Add it under Fallback.";
  };

  const runTest = async (id: string, call: () => Promise<string>) => {
    setTesting(id);
    if (id === "custom_stt") probe(p.customSttBaseUrl, true);
    if (id === "custom_polish") probe(p.customPolishBaseUrl, true);
    try {
      const message = await call();
      setStatus((s) => ({ ...s, [id]: { ok: true, message } }));
    } catch (e) {
      setStatus((s) => ({ ...s, [id]: { ok: false, message: String(e) } }));
    }
    setTesting(null);
  };

  /** Key field plus Test, the result replaces the sub line. */
  const keyField = (id: string, value: string, onChange: (v: string) => void, placeholder: string, test: () => Promise<string>) => (
    <div className="pv2-key">
      <SecretInput value={value} onChange={(v) => { setStatus((s) => ({ ...s, [id]: undefined })); onChange(v); }} placeholder={placeholder} />
      <Button variant="secondary" size="sm" disabled={testing === id} onClick={() => void runTest(id, test)}>
        {testing === id ? "Testing" : "Test"}
      </Button>
    </div>
  );
  const keySub = (id: string, fallback: ReactNode) => {
    const s = status[id];
    if (!s) return fallback;
    return <span className={`pv2-status ${s.ok ? "ok" : "bad"}`}>{s.ok && <CircleCheck size={13} />}{s.message}</span>;
  };

  // ------------------------------------------------------------ Accounts

  /** Accounts sign in, so filled in is connected. A server can be off: Custom says whether it
   *  answers, Local whether its on demand server runs right now. */
  const tileState = (id: Prov): TileState => {
    const none: TileState = { text: "Not set up", dot: "none" };
    if (id === "custom") {
      switch (reachSummary([p.customSttBaseUrl, p.customPolishBaseUrl].filter(set).map(reachOf))) {
        case "none": return none;
        case "running": return { text: "Running", dot: "on" };
        case "off": return { text: "Not running", dot: "off" };
        default: return { text: "Set up", dot: "idle" };
      }
    }
    if (id === "local") {
      if (server?.running || chain.localRunning) return { text: "Running", dot: "on" };
      return localReady ? { text: "On demand", dot: "idle" } : none;
    }
    return ready(id) ? { text: "Connected", dot: "on" } : none;
  };

  const tiles = (
    <div className="pv2-tiles" role="radiogroup" aria-label="Provider">
      {PROVIDERS.map((id) => {
        const st = tileState(id);
        return (
          <button key={id} type="button" role="radio" aria-checked={sel === id} className={`pv2-tile ${sel === id ? "on" : ""}`} onClick={() => setSel(id)}>
            <ProviderLogo id={id} size={18} />
            <span className="pv2-tile-name">{providerName(id)}</span>
            <span className={`pv2-tile-st ${st.dot}`}><span className={`pv2-dot ${st.dot}`} />{st.text}</span>
          </button>
        );
      })}
    </div>
  );

  const usageFoot = (left?: ReactNode) => (
    <div className="pv2-foot">
      {left ?? <span />}
      <span className="pv2-foot-r">
        <span>{usage(sel)}</span>
        {ready(sel) && <LinkButton onClick={() => setTab("fallback")}>Change order<ArrowRight size={13} /></LinkButton>}
      </span>
    </div>
  );

  const stored = "Stored on this PC only.";

  const groqCard = () => (
    <div className="card pv2-card">
      <Row label="API key" extra={<><External label="Get a key" url={GROQ_KEYS} /><span className="pv2-free">Free, no credit card</span></>} sub={keySub("groq", stored)}>
        {keyField("groq", p.groqApiKey, (v) => patch({ groqApiKey: v }), "gsk_...", () => api.testProvider("groq", p.groqApiKey))}
      </Row>
    </div>
  );

  const openrouterCard = () => (
    <div className="card pv2-card">
      <Row label="API key" extra={<External label="Get a key" url={OPENROUTER_KEYS} />} sub={keySub("openrouter", stored)}>
        {keyField("openrouter", p.openrouterApiKey, (v) => patch({ openrouterApiKey: v }), "sk-or-...", () => api.testProvider("openrouter", p.openrouterApiKey))}
      </Row>
    </div>
  );

  const cloudflareCard = () => {
    const on = cloudflareReady(p);
    const legacy = set(p.cloudflareBaseUrl);
    const card = (
      <div className="card pv2-card compact">
        <Row label="Account ID">
          <input
            className="input"
            value={p.cloudflareAccountId ?? ""}
            placeholder="Paste Account ID"
            spellCheck={false}
            autoComplete="off"
            onChange={(e) => { setStatus((s) => ({ ...s, cloudflare: undefined })); patch({ cloudflareAccountId: e.target.value.trim() }); }}
          />
        </Row>
        <Row label="API token" sub={keySub("cloudflare", stored)}>
          {keyField("cloudflare", p.cloudflareApiKey ?? "", (v) => patch({ cloudflareApiKey: v }), "Paste token", () => api.testCloudflare(p.cloudflareAccountId ?? "", p.cloudflareApiKey ?? ""))}
        </Row>
        {legacy && (
          <Row label="Worker URL" sub="Old setup with your own Worker, used while the account ID is empty.">
            <input className="input" value={p.cloudflareBaseUrl} spellCheck={false} autoComplete="off" onChange={(e) => patch({ cloudflareBaseUrl: e.target.value })} />
          </Row>
        )}
      </div>
    );
    if (on && !stepsOpen) {
      return (
        <>
          {card}
          {usageFoot(<LinkButton hint onClick={() => setStepsOpen(true)}><CircleHelp size={14} />How to get these<ChevronDown size={14} /></LinkButton>)}
        </>
      );
    }
    return (
      <>
        {card}
        <div className="pv2-steps-head">
          <span>How to get these</span>
          {on
            ? <LinkButton onClick={() => setStepsOpen(false)}>Hide<ChevronUp size={14} /></LinkButton>
            : <span className="pv2-steps-note">About 2 minutes, no credit card</span>}
        </div>
        <CloudflareSteps done={on} />
      </>
    );
  };

  // Custom transcription server: a loopback whisper.cpp address may be the server of the
  // model library, which Spechy can start and stop here; any other server only shows whether it answers.
  const sttUrl = p.customSttBaseUrl.trim();
  const sttWhisper = p.customSttApi === "whisper_cpp";
  const libPort = sttWhisper ? loopbackPort(sttUrl) : null;
  const ownServer = libPort !== null;
  const canStart = ownServer && !!server?.installed && installed.length > 0;
  const servedHere = ownServer && !!server?.running && server.port === libPort;
  const startFit = installed.find((m) => m.model.id === p.customSttModel) ?? installed.find((m) => m.recommended) ?? installed[0];
  const needsRestart = servedHere && !!startFit && server?.modelId !== startFit.model.id;
  const modelName = (id: string | null | undefined) => localModels.find((m) => m.model.id === id)?.model.name ?? id ?? "";

  const refreshChain = () => void safeCall(() => api.chainStatus(), "chainStatus", chain).then(setChain);
  const startCustom = async () => {
    if (!startFit || libPort === null) return;
    setServerBusy("start");
    setServerError("");
    try {
      setServer(await api.startLocalServer(startFit.model.id, libPort));
    } catch (e) {
      setServerError(String(e));
      void safeCall(() => api.localServerStatus(), "localServer", server).then(setServer);
    }
    setServerBusy(null);
    probe(sttUrl, true);
    refreshChain();
  };
  const stopCustom = async () => {
    setServerBusy("stop");
    setServerError("");
    setServer(await safeCall(() => api.stopLocalServer(), "localServerStopped", server));
    setServerBusy(null);
    probe(sttUrl, true);
    refreshChain();
  };

  /** Sub line of a server address: whether it answers, and what to do when it does not. */
  const reachLine = (url: string, advice: string, served?: string) => {
    const r = reachOf(url);
    if (r === "checking") return <span className="pv2-run"><span className="pv2-dot idle" />Checking</span>;
    if (r === "up") return <span className="pv2-run up"><span className="pv2-dot on" />Running{served ? `, ${served}` : ""}</span>;
    return <span className="pv2-run"><span className="pv2-dot off" />{advice ? `Not running. ${advice}` : "Not running"}</span>;
  };
  const sttLine = () => {
    if (!sttUrl) return sttWhisper ? "Where your whisper.cpp server listens." : undefined;
    if (serverBusy === "start") return <span className="pv2-run"><span className="pv2-dot idle" />Starting {startFit?.model.name ?? "the server"}</span>;
    if (serverError) return <span className="pv2-status bad">{serverError}</span>;
    const advice = canStart ? "" : ownServer ? "Set it up in the Model library." : startAdvice(sttUrl);
    return reachLine(sttUrl, advice, servedHere ? modelName(server?.modelId) : undefined);
  };
  const sttButton = () => {
    if (servedHere) {
      return needsRestart
        ? <Button size="sm" disabled={!!serverBusy} onClick={() => void startCustom()}><Play size={14} />{serverBusy === "start" ? "Starting" : "Restart"}</Button>
        : <Button variant="secondary" size="sm" disabled={!!serverBusy} onClick={() => void stopCustom()}><Square size={13} />{serverBusy === "stop" ? "Stopping" : "Stop"}</Button>;
    }
    if (canStart && reachOf(sttUrl) !== "up") {
      return <Button size="sm" disabled={!!serverBusy || reachOf(sttUrl) === "checking"} onClick={() => void startCustom()}><Play size={14} />{serverBusy === "start" ? "Starting" : "Start server"}</Button>;
    }
    if (sttWhisper) return <Button variant="secondary" size="sm" disabled={!sttUrl} onClick={() => { setServerError(""); probe(sttUrl, true); }}>Test</Button>;
    return null;
  };

  const customCard = () => (
    <div className={`card pv2-card compact ${customStage === "stt" && !sttWhisper ? "dense" : ""}`}>
      <div className="pv2-seg" role="tablist" aria-label="Server for">
        {(["stt", "polish"] as const).map((s) => (
          <button key={s} type="button" role="tab" aria-selected={customStage === s} className={customStage === s ? "on" : ""} onClick={() => setCustomStage(s)}>
            {s === "stt" ? "Transcription server" : "Cleanup server"}
          </button>
        ))}
      </div>
      {customStage === "stt" ? (
        <>
          <Row
            label="API"
            extra={sttWhisper && <LinkButton onClick={() => setLibrary("custom")}><Library size={13} />Model library</LinkButton>}
            sub={sttWhisper ? (ownServer || !sttUrl ? "The server Spechy can download and start." : "Your whisper.cpp server sets the model.") : "LM Studio, Speaches, LocalAI, your own."}
          >
            <Listbox
              value={p.customSttApi}
              options={API_OPTIONS}
              onChange={(v) => {
                const kind = v as ProvidersModel["customSttApi"];
                patch({ customSttApi: kind, customSttBaseUrl: kind === "whisper_cpp" && !p.customSttBaseUrl.trim() ? "http://127.0.0.1:8178" : p.customSttBaseUrl });
              }}
            />
          </Row>
          <Row label="Server address" sub={sttLine()}>
            <div className="pv2-key">
              <input
                className="input"
                value={p.customSttBaseUrl}
                placeholder={sttWhisper ? "http://127.0.0.1:8178" : "http://localhost:8000/v1"}
                spellCheck={false}
                autoComplete="off"
                onChange={(e) => { setServerError(""); patch({ customSttBaseUrl: e.target.value }); }}
              />
              {sttButton()}
            </div>
          </Row>
          {sttWhisper && ownServer && (
            <Row label="Model" sub={needsRestart ? "Restart the server to use it." : "Spechy starts the server with it."}>
              <Listbox value={p.customSttModel} options={libraryOptions(p.customSttModel)} onChange={(v) => patch({ customSttModel: v })} />
            </Row>
          )}
          {!sttWhisper && (
            <>
              <Row label="API key" sub={keySub("custom_stt", "Leave empty when it needs none.")}>
                {keyField("custom_stt", p.customSttApiKey, (v) => patch({ customSttApiKey: v }), "optional", () => api.testProvider("custom_stt", p.customSttApiKey))}
              </Row>
              <Row label="Model">
                <ModelPicker value={p.customSttModel} onChange={(m) => patch({ customSttModel: m })} source="custom_stt" placeholder="Pick or type a model" />
              </Row>
            </>
          )}
        </>
      ) : (
        <>
          <Row
            label="Server address"
            sub={set(p.customPolishBaseUrl) ? reachLine(p.customPolishBaseUrl, startAdvice(p.customPolishBaseUrl)) : "Any OpenAI compatible chat server, like Ollama."}
          >
            <input
              className="input"
              value={p.customPolishBaseUrl}
              placeholder="http://localhost:11434/v1"
              spellCheck={false}
              autoComplete="off"
              onChange={(e) => patch({ customPolishBaseUrl: e.target.value })}
            />
          </Row>
          <Row label="API key" sub={keySub("custom_polish", "Leave empty when it needs none.")}>
            {keyField("custom_polish", p.customPolishApiKey, (v) => patch({ customPolishApiKey: v }), "optional", () => api.testProvider("custom_polish", p.customPolishApiKey))}
          </Row>
          <Row label="Model">
            <ModelPicker value={p.customPolishModel} onChange={(m) => patch({ customPolishModel: m })} source="custom_polish" placeholder="Pick or type a model" />
          </Row>
        </>
      )}
    </div>
  );

  /** Spechy's own library server behind the custom address: Local does the same on demand. */
  const ownHint = () => customStage === "stt" && ownServer && (
    <div className="pv2-local-hint">
      <span>Local does this for you and starts it only when needed.</span>
      <LinkButton hint onClick={() => setSel("local")}>Open Local<ArrowRight size={13} /></LinkButton>
    </div>
  );

  const idle = p.localIdleMinutes ?? 2;
  const idleOptions = IDLE_OPTIONS.some((o) => o.value === String(idle)) ? IDLE_OPTIONS : [...IDLE_OPTIONS, { value: String(idle), label: `After ${idle} minutes` }];
  /** Installed library models for a server Spechy starts (Local, or Custom on its own address), plus a stored id that is gone. */
  const libraryOptions = (current: string): ListboxOption[] => {
    const opts: ListboxOption[] = [
      { value: "", label: "Best installed", hint: installed.length ? undefined : "none yet" },
      ...installed.map((m) => ({ value: m.model.id, label: m.model.name, hint: m.recommended ? "best fit" : undefined })),
    ];
    if (current && !installed.some((m) => m.model.id === current)) opts.push({ value: current, label: current, hint: "not installed" });
    return opts;
  };
  const localPick = localModels.find((m) => m.recommended);
  const localText = () => {
    if (!server?.installed) return "whisper.cpp is not installed yet.";
    if (!installed.length) return `No model yet.${localPick ? ` Best match: ${localPick.model.name}.` : ""}`;
    if (chain.localRunning || server.running) return chain.localStartedByChain ? `Running, stops after ${idle} minutes idle.` : "Running, started by you.";
    return "whisper.cpp on this PC, started when needed.";
  };
  const commitPort = (raw: string) => {
    const n = Number(raw);
    if (Number.isInteger(n) && n >= 1 && n <= 65535) patch({ localSttPort: n });
    setPortDraft(null);
  };

  const localCard = () => (
    <div className="card pv2-card compact">
      <Row label="Local model" extra={<LinkButton onClick={() => setLibrary("local")}><Library size={13} />Open library</LinkButton>} sub={localText()}>
        <Listbox value={p.localSttModel ?? ""} options={libraryOptions(p.localSttModel ?? "")} onChange={(v) => patch({ localSttModel: v })} />
      </Row>
      <Row label="Port" sub="Where the on demand server listens.">
        <input
          className="input pv2-port"
          inputMode="numeric"
          value={portDraft ?? String(p.localSttPort ?? 8178)}
          spellCheck={false}
          autoComplete="off"
          onChange={(e) => setPortDraft(e.target.value.replace(/[^0-9]/g, ""))}
          onBlur={(e) => commitPort(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter") commitPort((e.target as HTMLInputElement).value); }}
        />
      </Row>
      <Row label="Stop when idle" sub="A server you started keeps running.">
        <Listbox value={String(idle)} options={idleOptions} onChange={(v) => patch({ localIdleMinutes: Number(v) })} />
      </Row>
    </div>
  );

  const accounts = () => {
    switch (sel) {
      case "groq": return <>{groqCard()}{usageFoot()}</>;
      case "openrouter": return <>{openrouterCard()}{usageFoot()}</>;
      case "cloudflare": return cloudflareCard();
      case "custom": return <>{customCard()}{ownHint()}{usageFoot()}</>;
      case "local": return <>{localCard()}{usageFoot()}</>;
    }
  };

  // ------------------------------------------------------------ Transcription and Cleanup chains

  const modelFor = (id: string, stage: Stage) => {
    const effective = id === "auto" ? autoMain : id;
    if (stage === "stt") {
      switch (effective) {
        case "groq": return <ModelPicker value={p.groqModel} onChange={(m) => patch({ groqModel: m })} source="groq" recommended={GROQ_STT} audioOnly />;
        case "openrouter": return <ModelPicker value={p.openrouterSttModel} onChange={(m) => patch({ openrouterSttModel: m })} source="openrouter" recommended={OPENROUTER_STT} audioOnly />;
        case "cloudflare": return <ModelPicker value={p.cloudflareSttModel ?? ""} onChange={(m) => patch({ cloudflareSttModel: m })} source="cloudflare_stt" recommended={CLOUDFLARE_STT} audioOnly />;
        case "custom":
          // whisper.cpp has no model list: the server loads one model when it starts.
          if (sttWhisper) {
            return ownServer
              ? <Listbox value={p.customSttModel} options={libraryOptions(p.customSttModel)} onChange={(v) => patch({ customSttModel: v })} />
              : <span className="pv2-fixed">Set by your server</span>;
          }
          return <ModelPicker value={p.customSttModel} onChange={(m) => patch({ customSttModel: m })} source="custom_stt" placeholder="Pick or type a model" />;
        case "local": return <Listbox value={p.localSttModel ?? ""} options={libraryOptions(p.localSttModel ?? "")} onChange={(v) => patch({ localSttModel: v })} />;
      }
    } else {
      switch (effective) {
        case "groq": return <ModelPicker value={p.groqPolishModel} onChange={(m) => patch({ groqPolishModel: m })} source="groq" recommended={GROQ_POLISH} />;
        case "openrouter": return <ModelPicker value={p.polishModel} onChange={(m) => patch({ polishModel: m })} source="openrouter" recommended={OPENROUTER_POLISH} />;
        case "cloudflare": return <ModelPicker value={p.cloudflarePolishModel ?? ""} onChange={(m) => patch({ cloudflarePolishModel: m })} source="cloudflare_polish" recommended={CLOUDFLARE_POLISH} />;
        case "custom": return <ModelPicker value={p.customPolishModel} onChange={(m) => patch({ customPolishModel: m })} source="custom_polish" placeholder="Pick or type a model" />;
      }
    }
    return <span />;
  };

  const chainEditor = (stage: Stage) => {
    const list = stage === "stt" ? sttChain : polishChain;
    const pool: string[] = stage === "stt" ? PROVIDERS : PROVIDERS.filter((id) => id !== "local");
    const setList = (next: string[]) => {
      const [main, ...rest] = next;
      if (stage === "stt") patch({ sttProvider: main as SttProvider, sttFallbacks: cleanFallbacks(rest, main, STT_FALLBACK_IDS) });
      else patch({ polishProvider: main as PolishProvider, polishFallbacks: cleanFallbacks(rest, main, POLISH_FALLBACK_IDS) });
    };
    const options = (current: string): ListboxOption[] => {
      const usable = pool.filter((id) => readyFor(id, stage) || id === current);
      const missing = pool.filter((id) => !readyFor(id, stage) && id !== current);
      const opt = (id: string, disabled: boolean, hint?: string, divider = false): ListboxOption =>
        ({ value: id, label: providerName(id), icon: <ProviderLogo id={id} size={15} />, disabled, hint, divider });
      return [
        ...(current === "auto" ? [{ value: "auto", label: "Auto", hint: "Groq, then OpenRouter" }] : []),
        ...usable.map((id) => {
          const taken = id !== current && list.includes(id);
          return opt(id, taken, taken ? "In use" : undefined);
        }),
        ...missing.map((id, i) => opt(id, true, "Not set up", i === 0)),
      ];
    };
    const addable = pool.filter((id) => readyFor(id, stage) && !list.includes(id) && !(list[0] === "auto" && id === autoMain));
    return (
      <div className="card pv2-chain">
        {list.map((id, i) => (
          <div key={`${i}-${id}`} className="pv2-slot">
            <span className={`pv2-slot-label ${i === 0 ? "main" : ""}`}>{i === 0 ? "Main" : `Fallback ${i}`}</span>
            <Listbox value={id} options={options(id)} menuWidth="content" onChange={(v) => setList(list.map((x, j) => (j === i ? v : x)))} />
            {modelFor(id, stage)}
            {i === 0 ? <span /> : (
              <IconButton label={`Remove ${providerName(id)}`} onClick={() => setList(list.filter((_, j) => j !== i))}><X size={15} /></IconButton>
            )}
          </div>
        ))}
        <div className="pv2-add">
          <span className="pv2-add-anchor" ref={addAnchor[stage]}>
            <Button
              variant="ghost"
              size="sm"
              disabled={!addable.length}
              title={addable.length ? undefined : "Connect another provider under Accounts first"}
              aria-haspopup="menu"
              aria-expanded={adding === stage}
              onClick={() => setAdding(adding === stage ? null : stage)}
            >
              <Plus size={15} />Add fallback
            </Button>
          </span>
          <Menu open={adding === stage} onClose={() => setAdding(null)} align="left" anchor={addAnchor[stage]}>
            {addable.map((id) => (
              <button key={id} type="button" className="menu-item" onClick={() => { setAdding(null); setList([...list, id]); }}>
                <ProviderLogo id={id} size={15} />{providerName(id)}
              </button>
            ))}
          </Menu>
        </div>
      </div>
    );
  };

  const minWords = p.polishMinWords ?? 0;
  const shortOptions = SHORT_OPTIONS.some((o) => o.value === String(minWords)) ? SHORT_OPTIONS : [...SHORT_OPTIONS, { value: String(minWords), label: `Up to ${minWords} words` }];

  const localInChain = sttChain.includes("local");

  return (
    <div className="pv2">
      <div className="pv2-tabbar" ref={tabBar}>
        <Tabs<Tab> value={tab} onChange={setTab} items={TABS} />
        <div ref={tabMark} className="pv2-tab-mark" aria-hidden="true" />
      </div>
      <div key={tab} className={`pv2-pane ${enterFrom ? `from-${enterFrom}` : ""}`}>
      {tab === "accounts" && (
        <>
          {tiles}
          {accounts()}
        </>
      )}
      {tab === "fallback" && (
        <>
          <p className="pv2-sub">The next one takes over when a provider is rate limited, offline or too slow.</p>
          <div className="pv2-fb-head"><AudioLines size={15} />Transcription</div>
          {chainEditor("stt")}
          <Pauses pauses={activePauses(chain, "stt")} />
          {!localInChain && (
            <div className="pv2-local-hint">
              <span>Prefer to keep audio on this PC?</span>
              <LinkButton hint onClick={() => setLibrary("local")}><Library size={13} />Model library</LinkButton>
            </div>
          )}
          <div className="pv2-fb-head gap"><Sparkles size={15} />Cleanup</div>
          {chainEditor("polish")}
          <Pauses pauses={activePauses(chain, "polish")} />
        </>
      )}
      {tab === "cleanup" && (
        <>
          <CleanupLevel value={p.polishLevel ?? "balanced"} onChange={(v) => patch({ polishLevel: v })} />
          <div className="pv2-foot pv2-cl-foot">
            <span className="pv2-cl-skip">
              Skip short dictations
              <Listbox className="pv2-cl-skip-box" value={String(minWords)} options={shortOptions} onChange={(v) => patch({ polishMinWords: Number(v) })} />
            </span>
            <LinkButton onClick={() => navigate("style")}>Tone per app is in Style<ArrowRight size={13} /></LinkButton>
          </div>
        </>
      )}
      </div>
      {library && (
        <ModelLibrary
          onClose={() => { setLibrary(null); refreshLocal(); }}
          onUse={(fit, port) => {
            if (library === "local") patch({ localSttModel: fit.model.id, localSttPort: port });
            else patch({ customSttApi: "whisper_cpp", customSttModel: fit.model.id, customSttBaseUrl: `http://127.0.0.1:${port}`, customSttApiKey: "" });
          }}
        />
      )}
    </div>
  );
}
