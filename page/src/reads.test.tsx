import { screen, waitFor } from "@testing-library/dom";
import { describe, expect, it } from "vitest";
import { readsFor } from "./store";
import { renderWithFakeHost } from "./test/connect";

/** How far apart the notices come: Prompting Time's watcher sends one at most every 250 ms, but the fake
 * host answers at once, so a shorter gap reads the same. */
const GAP_MS = 50;

/** The reads the page makes, by action, for ten notices of `files` GAP_MS apart once `route` has
 * drawn and read what it shows. */
async function readsForTenNotices(route: string, files: string[], drawn: () => Promise<unknown>) {
  const host = renderWithFakeHost({ openOnReady: route });
  await drawn();
  // The reads the route made as it opened, and the panel's after them.
  await new Promise((resolve) => setTimeout(resolve, GAP_MS));
  const before = host.calls().length;
  for (let i = 0; i < 10; i++) {
    // Each with the temporary file Golem wrote it through, as Prompting Time's notices name it.
    host.changed(files.flatMap((file) => [file.replace(/([^/]+)$/, ".$1.Zz9Yx8"), file]));
    await new Promise((resolve) => setTimeout(resolve, GAP_MS));
  }
  const counts: Record<string, number> = {};
  for (const [action] of host.calls().slice(before)) counts[action] = (counts[action] ?? 0) + 1;
  return counts;
}

describe("what a change notice reads", () => {
  it("routes each file of Golem's state folder to what it can change", () => {
    expect(readsFor(["runs-changed"])).toEqual({ all: false, runs: true, experiments: new Set() });
    // Golem writes each file whole through a temporary file beside it, which the notice names too.
    expect(readsFor([".runs-changed.Ab12Cd", "runs-changed"])).toEqual({ all: false, runs: true, experiments: new Set() });
    expect(readsFor(["experiments/exp-1/.views.json.x9Y8z7"])).toEqual({ all: false, runs: false, experiments: new Set(["exp-1"]) });
    expect(readsFor([".settings.toml.Ab12Cd"]).all).toBe(true);
    expect(readsFor(["experiments/exp-1/views.json", "archives/exp-2.tar.xz", "experiments/exp-1/transcripts/a.json"])).toEqual({
      all: false,
      runs: false,
      experiments: new Set(["exp-1", "exp-2"]),
    });
    // The agent's work, eevee's transcripts, locks, confirmation requests, and the run database,
    // whose writes touch runs-changed too, change nothing the page shows.
    expect(readsFor(["chat-work/chat-1/notes.md", "chats/.transcripts/x/1.jsonl", "locks/a", "run.lock", "chat-level-request.json", "runs.db-wal", "provider-owner"])).toEqual({
      all: false,
      runs: false,
      experiments: new Set(),
    });
    // Settings, provider checks, sign-ins, any other file, and an unknown change read everything.
    for (const files of [["settings.toml"], ["providers.json"], ["sign-in.json"], ["something-new"], null, []]) expect(readsFor(files).all).toBe(true);
  });

  it("reads only the chat while its agent writes beside a finished hill climb", { timeout: 10_000 }, async () => {
    const counts = await readsForTenNotices("/hillclimbs/chat/chat-000done", ["runs-changed"], () => screen.findByRole("heading", { name: "Result" }));
    expect(counts).toEqual({ "chat-read": 10 });
  });

  it("reads a running hill climb's status beside its chat, and its result only when the status moved", { timeout: 10_000 }, async () => {
    const counts = await readsForTenNotices("/hillclimbs/chat/chat-000ask1", ["runs-changed"], () => screen.findAllByText(/Does stating the point first help drafts/));
    expect(counts).toEqual({ "chat-read": 10, "experiment-status": 10, experiments: 10 });
  });

  it("reads nothing for a finished hill climb's page until a file in its folder changes", { timeout: 10_000 }, async () => {
    expect(await readsForTenNotices("/hillclimbs/exp-0000done", ["runs-changed"], () => screen.findByRole("heading", { name: "Result" }))).toEqual({});
  });

  it("reads a finished hill climb again, result and all, when a file in its folder changes", { timeout: 10_000 }, async () => {
    expect(await readsForTenNotices("/hillclimbs/exp-0000done", ["experiments/exp-0000done/views.json"], () => screen.findByRole("heading", { name: "Result" }))).toEqual({
      "experiment-status": 10,
      "experiment-results": 10,
    });
  });

  it("reads the hill climb beside a chat, and not the chat, when a file in its folder changes", { timeout: 10_000 }, async () => {
    const shown = () => screen.findByRole("heading", { name: "Result" });
    expect(await readsForTenNotices("/hillclimbs/chat/chat-000done", ["experiments/exp-0000done/views.json"], shown)).toEqual({
      "experiment-status": 10,
      "experiment-results": 10,
      experiments: 10,
    });
  });

  it("reads nothing beside a chat for a hill climb it doesn't link", { timeout: 10_000 }, async () => {
    expect(await readsForTenNotices("/hillclimbs/chat/chat-000done", ["experiments/exp-0000run1/views.json"], () => screen.findByRole("heading", { name: "Result" }))).toEqual({});
  });

  it("reads both lists on the hill climbs page", { timeout: 10_000 }, async () => {
    expect(await readsForTenNotices("/hillclimbs", ["runs-changed"], () => screen.findByRole("region", { name: "Untitled chat" }))).toEqual({ experiments: 10, chats: 10 });
  });

  it("reads nothing for the agent's own files", { timeout: 10_000 }, async () => {
    expect(await readsForTenNotices("/hillclimbs/chat/chat-000ask1", ["chat-work/chat-000ask1/notes.md"], () => screen.findAllByText(/Does stating the point first help drafts/))).toEqual({});
  });
});
