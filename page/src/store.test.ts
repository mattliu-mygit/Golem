import { createRoot, flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as fixtures from "./fixtures";
import { CallError, type PageMessage } from "./protocol";
import { createPageStore, HOLD_MS } from "./store";

/** A store wired to a host the test answers by hand. */
function storeWithHost() {
  const posted: PageMessage[] = [];
  let toPage: (data: unknown) => void = () => {};
  const store = createRoot(() =>
    createPageStore({
      post: (message) => posted.push(message as PageMessage),
      listen: (receive) => {
        toPage = receive;
        return () => {};
      },
    }),
  );
  const send = (message: object) => toPage({ version: 2, ...message });
  /** The id of the last call of action. */
  const lastCall = (action: string) => posted.flatMap((m) => (m.type === "call" && m.action === action ? [m.id] : [])).at(-1)!;
  const held = () => (flush(), store.held());
  return { store, send, lastCall, held };
}

describe("the page store", () => {
  beforeEach(() => vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] }));
  afterEach(() => vi.useRealTimers());

  it("holds the action buttons while an action runs, for HOLD_MS after its reply, and HOLD_MS after an open in that time", async () => {
    const { store, send, lastCall, held } = storeWithHost();
    send({ type: "open", route: "/runs/run-1" });
    expect(held()).toBe(false);

    const continued = store.continueRun("run-1");
    expect(held()).toBe(true);
    send({ type: "result", reply_to: lastCall("continue"), json: { format: 1, run_id: "run-1", status: "judging", route: "/runs/run-1" } });
    await continued;
    expect(held()).toBe(true);

    // Prompting Time opens the next item 400 ms after the reply, which holds the buttons 600 ms more.
    vi.advanceTimersByTime(400);
    send({ type: "open", route: "/runs/run-2" });
    vi.advanceTimersByTime(HOLD_MS - 1);
    expect(held()).toBe(true);
    vi.advanceTimersByTime(1);
    expect(held()).toBe(false);

    // An open after the hold ended holds nothing.
    send({ type: "open", route: "/runs/run-3" });
    expect(held()).toBe(false);
  });

  it("doesn't hold the buttons while a sign-in or a tool runs, only for HOLD_MS after its reply", async () => {
    const { store, send, lastCall, held } = storeWithHost();
    const signIn = store.signIn("claude");
    const tool = store.runTool("backfill", ["--start", "2026-10-01"]);
    expect(held()).toBe(false);

    send({ type: "result", reply_to: lastCall("sign-in"), json: { sign_in: null, providers: { format: 1, checked_at: null, providers: [] } } });
    await signIn;
    expect(held()).toBe(true);
    vi.advanceTimersByTime(HOLD_MS);
    expect(held()).toBe(false);

    // A short action that runs when the tool replies keeps holding until its own reply.
    const rerun = store.rerun("run-1");
    send({ type: "result", reply_to: lastCall("backfill"), json: { tool: "backfill", state: "done", args: {}, started_at: "x", finished_at: "y", exit_code: 0, output: "" } });
    await tool;
    vi.advanceTimersByTime(HOLD_MS);
    expect(held()).toBe(true);
    send({ type: "result", reply_to: lastCall("rerun"), json: { route: "/runs/run-2" } });
    await rerun;
    vi.advanceTimersByTime(HOLD_MS);
    expect(held()).toBe(false);
  });

  it("rejects a refusal with Golem's stderr as the reason, and holds after it too", async () => {
    const { store, send, lastCall, held } = storeWithHost();
    const rerun = store.rerun("run-1");
    const stderr = "Can't rerun run-1: judge GPT-5.6 Sol is no longer in the catalog.\n";
    send({ type: "error", reply_to: lastCall("rerun"), message: "bin/golem exited with 1.", stage: "preview", exit_code: 1, stderr });
    const error = await rerun.catch((e: unknown) => e);
    expect(error).toBeInstanceOf(CallError);
    expect((error as CallError).message).toBe(stderr.trim());
    expect((error as CallError).failure).toEqual({ stage: "preview", exit_code: 1, stderr });
    expect(held()).toBe(true);
    vi.advanceTimersByTime(HOLD_MS);
    expect(held()).toBe(false);
  });

  it("rejects with the host's message when the command wrote nothing on stderr", async () => {
    const { store, send, lastCall } = storeWithHost();
    const rerun = store.rerun("run-1");
    send({ type: "error", reply_to: lastCall("rerun"), message: "Nothing ran: the confirmation was cancelled.", stage: "cancelled" });
    expect(((await rerun.catch((e: unknown) => e)) as CallError).message).toBe("Nothing ran: the confirmation was cancelled.");
  });

  it("shows light or dark as Prompting Time's theme message says", () => {
    const { send } = storeWithHost();
    const root = document.documentElement;
    try {
      send({ type: "theme", mode: "dark" });
      expect(root).toHaveAttribute("data-theme", "dark");
      send({ type: "theme", mode: "light" });
      expect(root).toHaveAttribute("data-theme", "light");
      send({ type: "theme", mode: "system" });
      expect(root).toHaveAttribute("data-theme", "light");
    } finally {
      root.removeAttribute("data-theme");
    }
  });

  // Prompting Time runs a page's calls at once, so their replies can land in any order.
  describe("reads that reply out of order", () => {
    const settle = async () => {
      for (let i = 0; i < 5; i++) await Promise.resolve();
      flush();
    };
    const run = (status: string) => ({ format: 1, run: { ...fixtures.detail(fixtures.cards()[0]), run_id: "run-1", status } });
    const runs = (ids: string[]) => ({ format: 1, runs: ids.map((run_id) => ({ ...fixtures.cards()[0], run_id })) });

    it("keeps the newer of two reads of the open run when the older replies last", async () => {
      const { send, lastCall, store } = storeWithHost();
      send({ type: "open", route: "/runs/run-1" });
      const older = lastCall("run");
      send({ type: "changed", files: ["runs-changed"] });
      const newer = lastCall("run");
      send({ type: "result", reply_to: newer, json: run("complete") });
      await settle();
      send({ type: "result", reply_to: older, json: run("scoring") });
      await settle();
      expect(store.state.run?.status).toBe("complete");
    });

    it("keeps the newer of two reads of the run list when the older replies last", async () => {
      const { send, lastCall, store } = storeWithHost();
      send({ type: "open", route: "/" });
      const older = lastCall("runs");
      send({ type: "changed", files: ["runs-changed"] });
      const newer = lastCall("runs");
      send({ type: "result", reply_to: newer, json: runs(["run-new", "run-1"]) });
      await settle();
      send({ type: "result", reply_to: older, json: runs(["run-1"]) });
      await settle();
      expect(store.state.runs?.runs.map((card) => card.run_id)).toEqual(["run-new", "run-1"]);
    });

    it("drops a read of a route the user left, and of a span the user changed", async () => {
      const { send, lastCall, store } = storeWithHost();
      send({ type: "open", route: "/runs/run-1" });
      const left = lastCall("run");
      send({ type: "open", route: "/runs/run-2" });
      send({ type: "result", reply_to: left, json: run("complete") });
      await settle();
      expect(store.state.run).toBeNull();

      const today = lastCall("runs");
      store.setSpan("all");
      send({ type: "result", reply_to: today, json: runs(["run-1"]) });
      await settle();
      expect(store.state.runs).toBeNull();
    });
  });
});
