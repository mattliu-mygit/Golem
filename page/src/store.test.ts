import { createRoot, flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CallError, type PageMessage } from "solid-ditto/plugin-page";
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
    send({ type: "open", route: "/hillclimbs/exp-1" });
    expect(held()).toBe(false);

    const cancelled = store.experimentAction("experiment-cancel", "exp-1");
    expect(held()).toBe(true);
    send({ type: "result", reply_to: lastCall("experiment-cancel"), json: { format: 1, experiment_id: "exp-1", status: "cancelled" } });
    await cancelled;
    expect(held()).toBe(true);

    // Prompting Time opens the next item 400 ms after the reply, which holds the buttons 600 ms more.
    vi.advanceTimersByTime(400);
    send({ type: "open", route: "/hillclimbs/exp-2" });
    vi.advanceTimersByTime(HOLD_MS - 1);
    expect(held()).toBe(true);
    vi.advanceTimersByTime(1);
    expect(held()).toBe(false);

    // An open after the hold ended holds nothing.
    send({ type: "open", route: "/hillclimbs/exp-3" });
    expect(held()).toBe(false);
  });

  it("doesn't hold the buttons while a sign-in runs, only for HOLD_MS after its reply", async () => {
    const { store, send, lastCall, held } = storeWithHost();
    const signIn = store.signIn("claude");
    expect(held()).toBe(false);

    // A short action that runs meanwhile holds until its own reply, and the sign-in's reply then
    // keeps holding.
    const cancelled = store.experimentAction("experiment-cancel", "exp-1");
    expect(held()).toBe(true);
    send({ type: "result", reply_to: lastCall("sign-in"), json: { sign_in: null, providers: { format: 1, checked_at: null, providers: [] } } });
    await signIn;
    vi.advanceTimersByTime(HOLD_MS);
    expect(held()).toBe(true);
    send({ type: "result", reply_to: lastCall("experiment-cancel"), json: { format: 1, experiment_id: "exp-1", status: "cancelled" } });
    await cancelled;
    vi.advanceTimersByTime(HOLD_MS);
    expect(held()).toBe(false);
  });

  it("rejects a refusal with Golem's stderr as the reason, and holds after it too", async () => {
    const { store, send, lastCall, held } = storeWithHost();
    const started = store.experimentAction("experiment-start", "exp-1", ["--revision", "1"]);
    const stderr = "Experiment exp-1 is done; only a draft starts.\n";
    send({ type: "error", reply_to: lastCall("experiment-start"), message: "bin/golem exited with 1.", stage: "preview", exit_code: 1, stderr });
    const error = await started.catch((e: unknown) => e);
    expect(error).toBeInstanceOf(CallError);
    expect((error as CallError).message).toBe(stderr.trim());
    expect((error as CallError).failure).toEqual({ stage: "preview", exit_code: 1, stderr });
    expect(held()).toBe(true);
    vi.advanceTimersByTime(HOLD_MS);
    expect(held()).toBe(false);
  });

  it("rejects with the host's message when the command wrote nothing on stderr", async () => {
    const { store, send, lastCall } = storeWithHost();
    const started = store.experimentAction("experiment-start", "exp-1", ["--revision", "1"]);
    send({ type: "error", reply_to: lastCall("experiment-start"), message: "Nothing ran: the confirmation was cancelled.", stage: "cancelled" });
    expect(((await started.catch((e: unknown) => e)) as CallError).message).toBe("Nothing ran: the confirmation was cancelled.");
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
    const chat = (status: string) => ({ chat_id: "chat-1", created_at: "x", harness: "devin", experiments: [], chat: { format: 1, id: "1", status, items: [], queue: [], queue_held: false } });

    it("keeps the newer of two reads of the open chat when the older replies last", async () => {
      const { send, lastCall, store } = storeWithHost();
      send({ type: "open", route: "/hillclimbs/chat/chat-1" });
      const older = lastCall("chat-read");
      send({ type: "changed", files: ["runs-changed"] });
      const newer = lastCall("chat-read");
      send({ type: "result", reply_to: newer, json: chat("idle") });
      await settle();
      send({ type: "result", reply_to: older, json: chat("running") });
      await settle();
      expect(store.state.chat?.chat.status).toBe("idle");
    });

    it("drops a read of a route the user left", async () => {
      const { send, lastCall, store } = storeWithHost();
      send({ type: "open", route: "/hillclimbs/chat/chat-1" });
      const left = lastCall("chat-read");
      send({ type: "open", route: "/hillclimbs/chat/chat-2" });
      send({ type: "result", reply_to: left, json: chat("idle") });
      await settle();
      expect(store.state.chat).toBeNull();
    });
  });
});
