import { createSignal, createStore, reconcile } from "solid-js";
import { applyTheme } from "solid-ditto";
import { CallError, PROTOCOL_VERSION, readHostMessage, type ProviderCheck, type Settings } from "./protocol";
import type { ChatDetail, ChatList, NewChat } from "./hillclimb/chatTypes";
import type { Experiment, ExperimentCard, ExperimentList, ExperimentPlan, ExperimentResults } from "./shared/types";

/** How the page reaches its host: in Prompting Time, the parent window; in tests, the fake host. */
export interface HostLink {
  post(message: unknown): void;
  /** Calls receive with each message the host sends, until the returned function is called. */
  listen(receive: (data: unknown) => void): () => void;
}

/** The parent window. Only messages from it count, and the page posts only to it. The page's
 * sandbox gives it an opaque origin, so it posts to any origin. */
export function parentLink(): HostLink {
  return {
    post: (message) => window.parent.postMessage(message, "*"),
    listen: (receive) => {
      const onMessage = (event: MessageEvent) => {
        if (event.source === window.parent) receive(event.data);
      };
      window.addEventListener("message", onMessage);
      return () => window.removeEventListener("message", onMessage);
    },
  };
}

/** What a route shows: the hill climbs and their chats (at / and /hillclimbs), one hill climb, one
 * chat with one of its hill climbs, the provider checks, or Settings. Any other route shows the
 * hill climbs. */
export type Place =
  | { kind: "hillclimbs" }
  | { kind: "hillclimb"; experimentId: string }
  | { kind: "chat"; chatId: string }
  | { kind: "providers" }
  | { kind: "settings" };

export function placeOf(route: string): Place {
  if (route === "/providers") return { kind: "providers" };
  if (route === "/settings") return { kind: "settings" };
  const chat = /^\/hillclimbs\/chat\/([^/]+)$/.exec(route);
  if (chat) return { kind: "chat", chatId: decodeURIComponent(chat[1]) };
  const climb = /^\/hillclimbs\/([^/]+)$/.exec(route);
  if (climb) return { kind: "hillclimb", experimentId: decodeURIComponent(climb[1]) };
  return { kind: "hillclimbs" };
}

/** One hill climb as its page shows it: experiment-status, and, while it is a draft, its plan with
 * the problems that keep it from starting, and once it has a comparison, experiment-results. */
export interface HillClimb {
  detail: Experiment;
  plan: ExperimentPlan | null;
  results: ExperimentResults | null;
}

export interface PageState {
  route: string;
  /** The hill climbs, newest first, or null until they are first read. */
  experiments: ExperimentList | null;
  /** The open hill climb, or null while it is read; in a chat, the hill climb the chat shows beside
   * it (see chatShown), or null while it is read or when the chat has none. */
  experiment: HillClimb | null;
  /** The chats with the orchestrator agent, newest first, or null until they are first read. */
  chats: ChatList | null;
  /** The open chat, or null while it is read. */
  chat: ChatDetail | null;
  /** The open chat's hill climbs as the list shows them, oldest first, for its climb chart. */
  chatClimb: ExperimentCard[];
  /** The hill climb of the open chat the user picked to show beside it, kept while the agent writes
   * and the chat is read again; null, or one the chat doesn't link, shows its newest. */
  chatShown: string | null;
  /** Why the last read of the open chat's hill climb or climb failed, or null; the panel beside the
   * chat shows it. */
  chatPanelError: string | null;
  providers: ProviderCheck | null;
  /** The plugin's settings as get-settings prints them, the values Prompting Time's own Settings
   * tab shows. */
  settings: Settings | null;
  /** Why the last read failed, or null. */
  loadError: string | null;
  /** Whether check-providers runs now. */
  checking: boolean;
}

export type PageStore = ReturnType<typeof createPageStore>;

/** How long the action buttons stay disabled after an action's reply, or after an open that arrives
 * in that time: long enough for Prompting Time to open the next item the action moved past. */
export const HOLD_MS = 600;

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * The page's state, read from Golem through the host with page protocol 2: each read calls one
 * of the manifest's actions and returns a promise that settles with what it printed, or rejects with
 * the host's error. The page shows the route Prompting Time opens, starting at the hill climbs,
 * and reads again when files in Golem's state folder change.
 */
export function createPageStore(link: HostLink) {
  const [state, setState] = createStore<PageState>({
    route: "/",
    providers: null,
    settings: null,
    loadError: null,
    checking: false,
    experiments: null,
    experiment: null,
    chats: null,
    chat: null,
    chatClimb: [],
    chatShown: null,
    chatPanelError: null,
  });
  const waiting = new Map<number, { resolve: (json: unknown) => void; reject: (error: Error) => void }>();
  let lastId = 0;
  // The open route, kept beside the store, which applies a change only at its next flush, so reads
  // that finish after the user moved on are dropped.
  let route = "/";
  let chatShown: string | null = null;
  /** The hill climb a chat shows beside it: the one the user picked while the chat links it, else
   * its newest, or null when it has none. */
  const shownIn = (chat: ChatDetail): string | null => (chatShown !== null && chat.experiments.includes(chatShown) ? chatShown : (chat.experiments[0] ?? null));

  function call(action: string, args: string[] = []): Promise<unknown> {
    const id = ++lastId;
    return new Promise((resolve, reject) => {
      waiting.set(id, { resolve, reject });
      link.post({ version: PROTOCOL_VERSION, type: "call", id, action, args });
    });
  }

  // Prompting Time runs a page's calls at once, so two reads of one view can reply in either order.
  // Each read takes the next number, and a reply older than one the page already showed is dropped.
  function readOrder() {
    let started = 0;
    let shown = 0;
    return {
      next: () => ++started,
      /** Whether read `number` is no older than every read shown so far; if so, it counts as shown. */
      newest(number: number) {
        if (number < shown) return false;
        shown = number;
        return true;
      },
    };
  }
  const placeReads = readOrder();

  const failed = (asked: string, error: unknown) => {
    if (route === asked)
      setState((s) => {
        s.loadError = message(error);
      });
  };

  /** Reads the last provider check, which the tab sidebar counts on every tab and Providers shows.
   * It reads files only. */
  function readSidebar() {
    const asked = route;
    return (call("providers") as Promise<ProviderCheck>).then(
      (providers) =>
        setState((s) => {
          s.providers = providers;
        }),
      (error) => placeOf(asked).kind === "providers" && failed(asked, error),
    );
  }

  /** Reads what the route shows besides the sidebar; a read that lands after the route changed, or
   * after a newer read landed, is dropped. */
  async function readPlace() {
    const asked = route;
    const place = placeOf(asked);
    const number = placeReads.next();
    const current = () => route === asked && placeReads.newest(number);
    try {
      if (place.kind === "hillclimbs") {
        const [experiments, chats] = await Promise.all([call("experiments") as Promise<ExperimentList>, call("chats") as Promise<ChatList>]);
        if (current())
          setState((s) => {
            s.experiments = experiments;
            s.chats = chats;
            s.loadError = null;
          });
      } else if (place.kind === "hillclimb") {
        const experiment = await readHillClimb(place.experimentId);
        if (current())
          setState((s) => {
            s.experiment = experiment;
            s.loadError = null;
          });
      } else if (place.kind === "chat") {
        // The chat shows as soon as chat-read replies; the hill climb beside it is read after, and
        // a failure there shows in the panel, so it doesn't hold back the conversation.
        const chat = (await call("chat-read", ["--item", place.chatId])) as ChatDetail;
        if (!current()) return;
        setState((s) => {
          // Reconciled into the shown chat, so the items that didn't change keep their elements,
          // and an approval card the user is answering stays as it is, while the agent writes.
          if (s.chat?.chat_id === chat.chat_id) reconcile(chat, "id")(s.chat);
          else s.chat = chat;
          s.loadError = null;
        });
        const shown = shownIn(chat);
        try {
          const [experiment, listed] = await Promise.all([
            shown === null ? null : readHillClimb(shown),
            chat.experiments.length > 1 ? (call("experiments") as Promise<ExperimentList>) : null,
          ]);
          const linked = new Set(chat.experiments);
          const climb = (listed?.experiments ?? []).filter((card) => linked.has(card.experiment_id)).reverse();
          if (current())
            setState((s) => {
              // Dropped when the user picked another hill climb while this one was read.
              if (shownIn(chat) === shown) s.experiment = experiment;
              s.chatClimb = climb;
              s.chatPanelError = null;
            });
        } catch (error) {
          if (current())
            setState((s) => {
              s.chatPanelError = message(error);
            });
        }
      } else if (place.kind === "settings") {
        const settings = await readSettings();
        if (current())
          setState((s) => {
            s.settings = settings;
            s.loadError = null;
          });
      }
    } catch (error) {
      if (current()) failed(asked, error);
    }
  }

  /** One hill climb: experiment-status, and with it a draft's plan with the problems that keep it
   * from starting, and, once the experiment has a comparison, its result with the accept decision
   * and most-disagreed items. */
  async function readHillClimb(experimentId: string): Promise<HillClimb> {
    const item = ["--item", experimentId];
    const detail = (await call("experiment-status", item)) as Experiment;
    const [plan, results] = await Promise.all([
      detail.status === "draft" ? (call("experiment-plan", item) as Promise<ExperimentPlan>) : null,
      detail.comparison ? (call("experiment-results", item) as Promise<ExperimentResults>) : null,
    ]);
    return { detail, plan, results };
  }

  async function readSettings(): Promise<Settings> {
    const settings = await call("get-settings");
    if (typeof settings !== "object" || settings === null || Array.isArray(settings)) throw new Error("Golem didn't print its settings as JSON.");
    return settings as Settings;
  }

  /** Reads the sidebar and what the route shows. */
  function read() {
    void readSidebar();
    void readPlace();
  }

  // While an action the user pressed runs, and for HOLD_MS after its reply, the page holds every
  // action button disabled. Prompting Time may open the next item in that time, and an open in that
  // time holds them HOLD_MS more, so a second click can't act on the item it opened. The plain
  // variables decide; the signal only draws, since the store applies a write at its next flush.
  // A sign-in waits up to 10 minutes for the browser, so it holds the buttons only after its reply
  // (`holdingAfter`); while it runs, only its own button says so. The sign-in's code and cancel
  // buttons aren't held.
  const [held, setHeld] = createSignal(false);
  let running = 0;
  let release: ReturnType<typeof setTimeout> | undefined;
  function holdFor(ms: number) {
    clearTimeout(release);
    release = setTimeout(() => {
      release = undefined;
      setHeld(false);
    }, ms);
  }
  async function holding<T>(work: () => Promise<T>): Promise<T> {
    running++;
    clearTimeout(release);
    release = undefined;
    setHeld(true);
    try {
      return await work();
    } finally {
      if (--running === 0) holdFor(HOLD_MS);
    }
  }

  async function holdingAfter<T>(work: () => Promise<T>): Promise<T> {
    try {
      return await work();
    } finally {
      // An action that holds while it runs starts the hold itself when it replies.
      if (running === 0) {
        setHeld(true);
        holdFor(HOLD_MS);
      }
    }
  }

  function open(next: string) {
    if (release !== undefined) holdFor(HOLD_MS);
    if (next !== route) {
      route = next;
      chatShown = null;
      setState((s) => {
        s.route = next;
        s.chatShown = null;
        s.experiment = null;
        s.chat = null;
        s.chatPanelError = null;
        s.loadError = null;
      });
    }
    read();
  }

  const stop = link.listen((data) => {
    const host = readHostMessage(data);
    if (!host) return;
    switch (host.type) {
      case "open":
        open(host.route);
        break;
      case "changed":
        read();
        break;
      case "theme":
        applyTheme(host.mode);
        break;
      case "result":
      case "error": {
        const request = host.reply_to === undefined ? undefined : waiting.get(host.reply_to);
        if (!request) return;
        waiting.delete(host.reply_to!);
        // Golem writes a refusal's reason on stderr; the page shows it, or the host's message
        // when there is none.
        if (host.type === "error")
          request.reject(new CallError(host.stderr?.trim() || host.message, { stage: host.stage, exit_code: host.exit_code, stderr: host.stderr }));
        else request.resolve(host.json);
        break;
      }
    }
  });

  return {
    state,
    place: () => placeOf(state.route),
    /** Tells the host the page listens, and reads the hill climbs it starts on. */
    ready: () => {
      link.post({ version: PROTOCOL_VERSION, type: "ready" });
      read();
    },
    open,
    /** Reads the open tab again. */
    refresh: read,
    /** Whether the action buttons are disabled: while an action runs, and for HOLD_MS after. */
    held,
    /** held, read at once rather than at the signal's next flush, for a click handler that must not
     * send a second call while the first runs. */
    heldNow: () => running > 0 || release !== undefined,
    /** Runs a hill-climb action on the experiment: experiment-plan with --revision and a new plan,
     * experiment-start, experiment-cancel, experiment-resume, or skill-install, of which Prompting
     * Time confirms start, resume, and install first. Resolves with what the action printed, and
     * reads the experiment again after it, also when the plan changed since the page read it (exit
     * 10). */
    experimentAction: async (action: string, experimentId: string, args: string[] = []) => {
      try {
        return await holding(() => call(action, ["--item", experimentId, ...args]));
      } finally {
        void readPlace();
      }
    },
    /** Shows the open chat's hill climb beside it in place of its newest, and keeps it there while
     * the chat is read again, until another route opens. */
    showChatExperiment: (experimentId: string) => {
      if (experimentId === chatShown) return;
      chatShown = experimentId;
      setState((s) => {
        s.chatShown = experimentId;
      });
      void readPlace();
    },
    /** Starts a chat with the orchestrator agent and opens it. */
    newChat: async () => {
      const made = (await holding(() => call("chat-new"))) as NewChat;
      open(`/hillclimbs/chat/${encodeURIComponent(made.chat_id)}`);
    },
    /** Asks Prompting Time to delete the chat, which it does only after the user confirms, and goes
     * to the Hill climbs list. Rejects with the host's message, such as a cancelled confirmation. */
    deleteChat: async (chatId: string) => {
      await holding(() => call("chat-delete", ["--item", chatId]));
      open("/hillclimbs");
    },
    /** Runs a chat action on the chat: chat-send or chat-steer with the text, chat-approve with
     * --request and the answer, which Prompting Time confirms first, chat-cancel, or a queue action.
     * None runs paid work itself: each leaves the chat for the daemon, which relays it to the agent.
     * Reads the chat again after it, failed or not, and only then resolves with what the action
     * printed or rejects, so a caller sees the chat as it is now. Not held like the other actions,
     * since none opens another item. */
    chatAction: async (action: "chat-send" | "chat-approve" | "chat-cancel" | "chat-queue-edit" | "chat-queue-remove" | "chat-queue-resume" | "chat-steer", chatId: string, args: string[] = []) => {
      try {
        return await call(action, ["--item", chatId, ...args]);
      } finally {
        await readPlace();
      }
    },
    /** Runs the provider's login, after Prompting Time's confirmation, until it finishes; then
     * shows the provider check the action ran after it. `deviceAuth` runs Codex's device-code login. */
    signIn: async (provider: string, deviceAuth = false) => {
      const args = ["--item", provider, ...(deviceAuth ? ["--device-auth"] : [])];
      const done = (await holdingAfter(() => call("sign-in", args))) as { sign_in: ProviderCheck["sign_in"]; providers: ProviderCheck };
      setState((s) => {
        s.providers = { ...done.providers, sign_in: done.sign_in };
      });
      return done.sign_in;
    },
    sendSignInCode: (provider: string, code: string) => call("sign-in-code", ["--item", provider, "--code", code]),
    cancelSignIn: (provider: string) => call("sign-in-cancel", ["--item", provider]),
    /** Saves the changed settings with save-settings, as Prompting Time's Settings tab does, and
     * shows what Golem saved. Rejects with Golem's reason when it refuses a value. */
    saveSettings: async (changes: Settings) => {
      await call("save-settings", [JSON.stringify(changes)]);
      const settings = await readSettings();
      setState((s) => {
        s.settings = settings;
      });
    },
    /** Checks every provider now and shows the result. */
    checkProviders: async () => {
      setState((s) => {
        s.checking = true;
      });
      try {
        const providers = (await holding(() => call("check-providers"))) as ProviderCheck;
        setState((s) => {
          s.providers = { ...providers, sign_in: s.providers?.sign_in ?? null };
          s.loadError = null;
        });
      } catch (error) {
        setState((s) => {
          s.loadError = message(error);
        });
      } finally {
        setState((s) => {
          s.checking = false;
        });
      }
    },
    dispose: () => {
      stop();
      clearTimeout(release);
    },
  };
}
