// Custom server status in Settings > Providers: which address can be Spechy's own library
// server, what to say about a server that is off, and the tile summary. Run: npm test.
import { test } from "node:test";
import assert from "node:assert/strict";
import { loopbackPort, reachSummary, startAdvice } from "../src/lib/serverReach";

test("only a loopback address without a path can be the library server", () => {
  assert.equal(loopbackPort("http://127.0.0.1:8080"), 8080);
  assert.equal(loopbackPort(" http://localhost:8178/ "), 8178);
  assert.equal(loopbackPort("http://127.0.0.1"), 80);
  assert.equal(loopbackPort("http://192.168.1.20:8080"), null);
  assert.equal(loopbackPort("http://localhost:1234/v1"), null);
  assert.equal(loopbackPort("127.0.0.1:8080"), null);
  assert.equal(loopbackPort(""), null);
});

test("advice names the app behind a well known port", () => {
  assert.equal(startAdvice("http://localhost:1234/v1"), "Start it in LM Studio.");
  assert.equal(startAdvice("http://localhost:11434/v1"), "Start Ollama.");
  assert.equal(startAdvice("http://10.0.0.5:9000"), "Start it, then Test.");
  assert.equal(startAdvice("nonsense"), "Start it, then Test.");
});

test("the tile is running when any server answers and off only when all were checked", () => {
  assert.equal(reachSummary([]), "none");
  assert.equal(reachSummary(["down", "up"]), "running");
  assert.equal(reachSummary(["down", "down"]), "off");
  assert.equal(reachSummary(["down", "checking"]), "checking");
  assert.equal(reachSummary(["checking"]), "checking");
});
