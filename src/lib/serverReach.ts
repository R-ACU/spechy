// Custom server addresses in Settings > Providers: is this Spechy's own library server
// (which Spechy can start), and what to say when a server the user runs is off.

/** Port of a loopback address without a path (127.0.0.1 or localhost), else null:
 *  only there can the server of the model library be the one behind the address. */
export function loopbackPort(url: string): number | null {
  try {
    const u = new URL(url.trim());
    if (u.hostname !== "127.0.0.1" && u.hostname !== "localhost") return null;
    if (u.pathname !== "/" && u.pathname !== "") return null;
    return Number(u.port || (u.protocol === "https:" ? 443 : 80));
  } catch {
    return null;
  }
}

/** What to do about a server Spechy cannot start itself. */
export function startAdvice(url: string): string {
  try {
    const port = new URL(url.trim()).port;
    if (port === "1234") return "Start it in LM Studio.";
    if (port === "11434") return "Start Ollama.";
  } catch {
    /* not a url yet */
  }
  return "Start it, then Test.";
}

/** Whether a server answers at an address, from a cheap probe (no model call). */
export type Reach = "checking" | "up" | "down";

/** One status for several server addresses (Custom has one per stage): running when any
 *  answers, off only when every one was checked and none answers. */
export function reachSummary(states: Reach[]): "none" | "running" | "off" | "checking" {
  if (!states.length) return "none";
  if (states.includes("up")) return "running";
  return states.every((s) => s === "down") ? "off" : "checking";
}
