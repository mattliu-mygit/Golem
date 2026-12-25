import { createRoot, flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CallError, type PageMessage } from "solid-ditto/plugin-page";
import { createPageStore, HOLD_MS, joinChat } from "./store";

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
  /** The ids of the calls of action, in order. */
  const calls = (action: string) => posted.flatMap((m) => (m.type === "call" && m.action === action ? [m.id] : []));
  /** The id of the last call of action. */
  const lastCall = (action: string) => calls(action).at(-1)!;
  const held = () => (flush(), store.held());
  return { store, send, calls, lastCall, held };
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

  // Prompting Time sends the route the user opened right after the page says it is ready, so each
  // route opened directly reads the sidebar once and only its own data.
  describe("opening a route directly", () => {
    const settle = async () => {
      for (let i = 0; i < 5; i++) await Promise.resolve();
    };
    const PROVIDERS = { format: 1, checked_at: null, providers: [], sign_in: null };
    /** The reads of each action once the first providers read replied, since a second read of one
     * action waits for the first. */
    async function reads(send: (message: object) => void, calls: (action: string) => number[]) {
      await settle();
      send({ type: "result", reply_to: calls("providers")[0], json: PROVIDERS });
      await settle();
      return Object.fromEntries(["providers", "experiments", "chats", "experiment-status"].map((action) => [action, calls(action).length]));
    }

    it("reads the providers and the hill climb, not the hill climbs list, for /hillclimbs/<id>", async () => {
      const { store, send, calls } = storeWithHost();
      store.ready();
      send({ type: "open", route: "/hillclimbs/exp-1" });
      expect(await reads(send, calls)).toEqual({ providers: 1, experiments: 0, chats: 0, "experiment-status": 1 });
    });

    it("reads the providers and the hill climbs once for /", async () => {
      const { store, send, calls } = storeWithHost();
      store.ready();
      send({ type: "open", route: "/" });
      expect(await reads(send, calls)).toEqual({ providers: 1, experiments: 1, chats: 1, "experiment-status": 0 });
    });

    it("reads the providers once for /providers", async () => {
      const { store, send, calls } = storeWithHost();
      store.ready();
      send({ type: "open", route: "/providers" });
      expect(await reads(send, calls)).toEqual({ providers: 1, experiments: 0, chats: 0, "experiment-status": 0 });
    });

    it("reads only the hill climb when the user opens one from /", async () => {
      const { store, send, calls } = storeWithHost();
      store.ready();
      send({ type: "open", route: "/" });
      send({ type: "open", route: "/hillclimbs/exp-1" });
      expect(await reads(send, calls)).toEqual({ providers: 1, experiments: 1, chats: 1, "experiment-status": 1 });
    });
  });

  // Prompting Time runs a page's calls at once, so their replies can land in any order.
  describe("reads that reply out of order", () => {
    const settle = async () => {
      for (let i = 0; i < 5; i++) await Promise.resolve();
      flush();
    };
    const chat = (status: string) => ({ chat_id: "chat-1", created_at: "x", harness: "devin", experiments: [], chat: { format: 1, id: "1", status, items: [], queue: [], queue_held: false } });

    it("runs one read of the open chat at a time, and once more after it when changes came meanwhile", async () => {
      const { send, calls, lastCall, store } = storeWithHost();
      send({ type: "open", route: "/hillclimbs/chat/chat-1" });
      await settle();
      const first = lastCall("chat-read");
      // Three changes while the read runs ask for no read until it replies, then for one.
      for (let i = 0; i < 3; i++) send({ type: "changed", files: ["runs-changed"] });
      await settle();
      expect(calls("chat-read")).toHaveLength(1);
      send({ type: "result", reply_to: first, json: chat("running") });
      await settle();
      expect(calls("chat-read")).toHaveLength(2);
      send({ type: "result", reply_to: lastCall("chat-read"), json: chat("idle") });
      await settle();
      expect(store.state.chat?.chat.status).toBe("idle");
      expect(calls("chat-read")).toHaveLength(2);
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

describe("joinChat", () => {
  const note = (seq: number, text = `Note ${seq}.`) => ({ kind: "note" as const, id: `n${seq}`, text });
  /** A window of a chat of `total` items: seqs from first_seq to end, each a note. */
  const window = (first: number, end: number, total: number, text?: (seq: number) => string) => ({
    format: 1 as const,
    id: "1",
    status: "idle" as const,
    queue: [],
    queue_held: false,
    context: null,
    items: Array.from({ length: end - first }, (_, at) => note(first + at, text?.(first + at))),
    first_seq: first,
    has_older: first > 0,
    has_newer: end < total,
    total,
  });
  const seqs = (chat: ReturnType<typeof joinChat>) => [chat.first_seq, chat.items.length, chat.has_older, chat.total];

  it("puts an older window in front of the items held", () => {
    const held = window(170, 250, 250);
    const joined = joinChat(held, held, [window(90, 170, 250)]);
    expect(seqs(joined)).toEqual([90, 160, true, 250]);
    expect(joined.items[0]).toEqual(note(90));
  });

  it("takes a window's items in place of those held at the same seqs, and keeps the rest", () => {
    const held = window(90, 250, 250);
    const newest = window(171, 251, 251, (seq) => (seq === 200 ? "Rewritten." : `Note ${seq}.`));
    const joined = joinChat(newest, held, [newest]);
    expect(seqs(joined)).toEqual([90, 161, true, 251]);
    expect(joined.items[200 - 90]).toEqual(note(200, "Rewritten."));
    expect(joined.items.at(-1)).toEqual(note(250));
  });

  it("holds no older items across a gap the reads left", () => {
    const joined = joinChat(window(170, 250, 250), window(0, 160, 250), [window(170, 250, 250)]);
    expect(seqs(joined)).toEqual([170, 80, true, 250]);
  });
});
