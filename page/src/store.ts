import { createSignal, createStore, reconcile } from "solid-js";
import { applyTheme } from "solid-ditto";
import {
  CallError,
  PROTOCOL_VERSION,
  readHostMessage,
  type Analysis,
  type Batch,
  type Catalog,
  type ProviderCheck,
  type RunDetail,
  type RunList,
  type Selection,
  type SessionEstimates,
  type SessionList,
  type Settings,
  type ToolRun,
  type ToolRuns,
} from "./protocol";
import type { ChatDetail, ChatList, NewChat } from "./hillclimb/chatTypes";
import type { Experiment, ExperimentCard, ExperimentList, ExperimentPlan, ExperimentResults, RunConfig } from "./shared/types";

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

/** What a route shows: the run list, one run, two runs side by side, the hill climbs and their
 * chats, one hill climb, one chat with one of its hill climbs, Trends, New run (blank, or filled in
 * from the run in `?from=`), the provider checks, Tools, or Settings. Any other route shows the
 * list. */
export type Place =
  | { kind: "runs" }
  | { kind: "run"; runId: string }
  | { kind: "compare"; runIds: [string, string] }
  | { kind: "hillclimbs" }
  | { kind: "hillclimb"; experimentId: string }
  | { kind: "chat"; chatId: string }
  | { kind: "trends" }
  | { kind: "new"; from: string | null }
  | { kind: "providers" }
  | { kind: "tools" }
  | { kind: "settings" };

export function placeOf(route: string): Place {
  if (route === "/providers") return { kind: "providers" };
  if (route === "/tools") return { kind: "tools" };
  if (route === "/settings") return { kind: "settings" };
  if (route === "/trends") return { kind: "trends" };
  if (route === "/hillclimbs") return { kind: "hillclimbs" };
  const chat = /^\/hillclimbs\/chat\/([^/]+)$/.exec(route);
  if (chat) return { kind: "chat", chatId: decodeURIComponent(chat[1]) };
  const climb = /^\/hillclimbs\/([^/]+)$/.exec(route);
  if (climb) return { kind: "hillclimb", experimentId: decodeURIComponent(climb[1]) };
  const fresh = /^\/new(?:\?from=([^&]+))?$/.exec(route);
  if (fresh) return { kind: "new", from: fresh[1] ? decodeURIComponent(fresh[1]) : null };
  const pair = /^\/compare\/([^/]+)\/([^/]+)$/.exec(route);
  if (pair) return { kind: "compare", runIds: [decodeURIComponent(pair[1]), decodeURIComponent(pair[2])] };
  const match = /^\/runs\/([^/]+)$/.exec(route);
  return match ? { kind: "run", runId: decodeURIComponent(match[1]) } : { kind: "runs" };
}

/** What New run reads before it shows its form. */
export interface NewRunData {
  catalog: Catalog;
  sessions: SessionList;
  /** The run Edit and rerun started from. */
  from: RunDetail | null;
}

/** One hill climb as its page shows it: experiment-status, and, while it is a draft, its plan with
 * the problems that keep it from starting, and once it has a comparison, experiment-results. */
export interface HillClimb {
  detail: Experiment;
  plan: ExperimentPlan | null;
  results: ExperimentResults | null;
}

export interface RunSetup {
  selection: Selection;
  config: RunConfig;
  auto_run: boolean;
}

/** How far back the run list goes: today, the last 7 or 30 days, or all time. Older runs that
 * aren't done are listed whatever the span. */
export type Span = "today" | "week" | "month" | "all";

/** The days each span covers, today among them; all time has none. */
const SPAN_DAYS: Record<Span, number | null> = { today: 1, week: 7, month: 30, all: null };

/** The start of span's first day at midnight here, as `runs --since` takes it, or null for all time. */
export function sinceOf(span: Span, now = new Date()): string | null {
  const days = SPAN_DAYS[span];
  return days === null ? null : new Date(now.getFullYear(), now.getMonth(), now.getDate() - (days - 1)).toISOString();
}

/** A section of the run list: a status group of Prompting Time's status, or the drafts. */
export type SectionId = RunGroup | "draft";

export interface PageState {
  route: string;
  /** The runs of the span, and the older ones that aren't done, which the list and the tab
   * sidebar's count and status line read; null while they are read. */
  runs: RunList | null;
  /** The open run, or null while it is read. */
  run: RunDetail | null;
  /** The two runs Compare shows, or null while they are read. */
  compare: [RunDetail, RunDetail] | null;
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
  newRun: NewRunData | null;
  tools: ToolRuns | null;
  /** The plugin's settings as get-settings prints them, the values Prompting Time's own Settings
   * tab shows. */
  settings: Settings | null;
  /** Golem's analysis, kept across tabs since it takes up to minutes to read, and when it was read. */
  trends: Analysis | null;
  trendsReadAt: string | null;
  /** Whether trends reads now. */
  readingTrends: boolean;
  /** Why the last read failed, or null. */
  loadError: string | null;
  /** Whether check-providers runs now. */
  checking: boolean;
  /** The run list's search text and span, kept while the user opens a run. */
  runQuery: string;
  runSpan: Span;
  /** How many runs each section shows, past its first page, and the sections folded to their
   * header; a new search or span shows first pages again. */
  runLimits: Partial<Record<SectionId, number>>;
  runFolded: SectionId[];
  /** The run j and k selected in the list, kept while the user opens it. */
  runSelected: string | null;
  /** The runs checked in the list for an action on all of them; a new search or span clears it. */
  runChecked: string[];
}

/** The actions the run list runs on many runs at once. */
export type BatchAction = "continue" | "cancel" | "rerun" | "delete";

/** How a batch action went: the runs it acted on, and the runs the server refused, with why. */
export interface BatchOutcome {
  done: string[];
  failed: { item: string; error: string }[];
}

export type RunGroup = NonNullable<RunList["runs"][number]["group"]>;

export type PageStore = ReturnType<typeof createPageStore>;

/** The run in what `run --item` printed. Prompting Time hands the page any output that isn't whole
 * JSON as text. */
export function runIn(printed: unknown, runId: string): RunDetail {
  const run = typeof printed === "object" && printed !== null ? (printed as { run?: unknown }).run : undefined;
  if (typeof run === "object" && run !== null && (run as { run_id?: unknown }).run_id === runId) return run as RunDetail;
  throw new Error(`Golem printed ${runId} in a form the page can't read.`);
}

/** How long the action buttons stay disabled after an action's reply, or after an open that arrives
 * in that time: long enough for Prompting Time to open the next item the action moved past. */
export const HOLD_MS = 600;

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * The page's state, read from Golem through the host with page protocol 2: each read calls one
 * of the manifest's actions and returns a promise that settles with what it printed, or rejects with
 * the host's error. The page shows the route Prompting Time opens, starting at the run list, and
 * reads again when files in Golem's state folder change.
 */
export function createPageStore(link: HostLink) {
  const [state, setState] = createStore<PageState>({
    route: "/",
    runs: null,
    run: null,
    providers: null,
    newRun: null,
    tools: null,
    settings: null,
    trends: null,
    trendsReadAt: null,
    readingTrends: false,
    loadError: null,
    checking: false,
    runQuery: "",
    runSpan: "today",
    runLimits: {},
    runFolded: [],
    runSelected: null,
    runChecked: [],
    compare: null,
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
  // The open route and the run list's span, kept beside the store, which applies a change only at
  // its next flush, so reads that finish after the user moved on are dropped.
  let route = "/";
  let span: Span = "today";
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
  const runsReads = readOrder();
  const placeReads = readOrder();

  const failed = (asked: string, error: unknown) => {
    if (route === asked)
      setState((s) => {
        s.loadError = message(error);
      });
  };

  /** Reads the span's runs and the last provider check, which the tab sidebar counts on every tab
   * and the run list and Providers show. Both read files only. */
  function readSidebar() {
    const asked = route;
    const askedSpan = span;
    const since = sinceOf(askedSpan);
    const number = runsReads.next();
    const reads = [
      (call("runs", since === null ? [] : ["--since", since]) as Promise<RunList>).then(
        (runs) =>
          span === askedSpan &&
          runsReads.newest(number) &&
          setState((s) => {
            // Reconciled, so cards that didn't change keep their elements and an open ⋯ menu
            // or popover stays open when the runs are read again.
            if (s.runs) reconcile(runs, "run_id")(s.runs);
            else s.runs = runs;
            if (placeOf(route).kind === "runs") s.loadError = null;
          }),
        (error) => span === askedSpan && runsReads.newest(number) && placeOf(asked).kind === "runs" && failed(asked, error),
      ),
      (call("providers") as Promise<ProviderCheck>).then(
        (providers) =>
          setState((s) => {
            s.providers = providers;
          }),
        (error) => placeOf(asked).kind === "providers" && failed(asked, error),
      ),
    ];
    return Promise.all(reads);
  }

  /** Reads Trends: Golem's analysis, which reads CES and can take minutes, so it is read when
   * Trends first opens and on Read again, not on every change. */
  async function readTrends() {
    const asked = route;
    setState((s) => {
      s.readingTrends = true;
    });
    try {
      const trends = (await call("trends")) as Analysis;
      setState((s) => {
        s.trends = trends;
        s.trendsReadAt = new Date().toISOString();
        if (placeOf(route).kind === "trends") s.loadError = null;
      });
    } catch (error) {
      failed(asked, error);
    } finally {
      setState((s) => {
        s.readingTrends = false;
      });
    }
  }

  /** Reads what the route shows besides the sidebar; a read that lands after the route changed, or
   * after a newer read landed, is dropped. */
  async function readPlace() {
    const asked = route;
    const place = placeOf(asked);
    const number = placeReads.next();
    const current = () => route === asked && placeReads.newest(number);
    try {
      if (place.kind === "run") {
        const shown = runIn(await call("run", ["--item", place.runId]), place.runId);
        if (current())
          setState((s) => {
            // Reconciled into the shown run, so a fold the user opened stays open while the run
            // writes progress and the page reads it again.
            if (s.run?.run_id === shown.run_id) reconcile(shown, "id")(s.run);
            else s.run = shown;
            s.loadError = null;
          });
      } else if (place.kind === "compare") {
        const shown = await Promise.all(place.runIds.map((id) => call("run", ["--item", id]).then((printed) => runIn(printed, id))));
        if (current())
          setState((s) => {
            s.compare = [shown[0], shown[1]];
            s.loadError = null;
          });
      } else if (place.kind === "hillclimbs") {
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
          // and a permission card the user is answering stays as it is, while the agent writes.
          if (s.chat?.chat_id === chat.chat_id) reconcile(chat, "seq")(s.chat);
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
      } else if (place.kind === "new") {
        const [catalog, sessions, from] = await Promise.all([
          call("catalog") as Promise<Catalog>,
          call("sessions", ["--limit", "50"]) as Promise<SessionList>,
          place.from ? call("run", ["--item", place.from]).then((printed) => runIn(printed, place.from!)) : null,
        ]);
        if (current())
          setState((s) => {
            s.newRun = { catalog, sessions, from };
            s.loadError = null;
          });
      } else if (place.kind === "settings") {
        const settings = await readSettings();
        if (current())
          setState((s) => {
            s.settings = settings;
            s.loadError = null;
          });
      } else if (place.kind === "tools") {
        const tools = (await call("tools")) as ToolRuns;
        if (current())
          setState((s) => {
            s.tools = tools;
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

  /** Reads the sidebar and what the route shows. Trends reads only when it has nothing yet. */
  function read() {
    void readSidebar();
    if (placeOf(route).kind === "trends") {
      if (!state.trends && !state.readingTrends) void readTrends();
    } else void readPlace();
  }

  // While an action the user pressed runs, and for HOLD_MS after its reply, the page holds every
  // action button disabled. Prompting Time may open the next item in that time, and an open in that
  // time holds them HOLD_MS more, so a second click can't act on the item it opened. The plain
  // variables decide; the signal only draws, since the store applies a write at its next flush.
  // A sign-in waits up to 10 minutes for the browser and a tool can run for minutes, so those hold
  // the buttons only after their reply (`holdingAfter`); while they run, only their own button says
  // so. The sign-in's code and cancel buttons aren't held.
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
        s.run = null;
        s.compare = null;
        s.experiment = null;
        s.chat = null;
        s.chatPanelError = null;
        s.newRun = null;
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
        // New run and Trends read CES, too slow to repeat each time a run
        // writes progress; they read when they open and on Read again.
        void readSidebar();
        if (placeOf(route).kind !== "new" && placeOf(route).kind !== "trends") void readPlace();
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
    /** Tells the host the page listens, and reads the run list it starts on. */
    ready: () => {
      link.post({ version: PROTOCOL_VERSION, type: "ready" });
      read();
    },
    open,
    /** Sets the run list's search text, shows each section's first page, and clears the checked
     * runs, so an action never reaches a checked run the list no longer shows. */
    filterRuns: (query: string) =>
      setState((s) => {
        s.runQuery = query;
        s.runLimits = {};
        s.runChecked = [];
      }),
    /** Lists the runs from span on, and the older ones that aren't done, which reads them again,
     * from each section's first page and with no run checked. */
    setSpan: (next: Span) => {
      if (next === span) return;
      span = next;
      setState((s) => {
        s.runSpan = next;
        s.runs = null;
        s.runLimits = {};
        s.runChecked = [];
      });
      void readSidebar();
    },
    /** Shows `limit` runs of the section, Infinity for all of them. */
    showRuns: (section: SectionId, limit: number) =>
      setState((s) => {
        s.runLimits = { ...s.runLimits, [section]: limit };
      }),
    /** Folds the section to its header, or unfolds it. */
    foldSection: (section: SectionId, folded: boolean) =>
      setState((s) => {
        s.runFolded = folded ? [...s.runFolded.filter((id) => id !== section), section] : s.runFolded.filter((id) => id !== section);
      }),
    checkRuns: (runIds: string[]) =>
      setState((s) => {
        s.runChecked = runIds;
      }),
    selectRun: (runId: string | null) =>
      setState((s) => {
        s.runSelected = runId;
      }),
    /** Reads the open tab again, including Trends and New run, which changes don't reread. */
    refresh: () => {
      void readSidebar();
      if (placeOf(route).kind === "trends") void readTrends();
      else void readPlace();
    },
    /** Whether the action buttons are disabled: while an action runs, and for HOLD_MS after. */
    held,
    /** held, read at once rather than at the signal's next flush, for a click handler that must not
     * send a second call while the first runs. */
    heldNow: () => running > 0 || release !== undefined,
    /** Asks Prompting Time to delete the run, which it does only after the user confirms. Resolves
     * when the run is gone; rejects with the host's message, such as a cancelled confirmation. */
    deleteRun: async (runId: string) => {
      await holding(() => call("delete", ["--item", runId]));
      open("/");
    },
    /** Asks Prompting Time to rerun the run with the same settings, which it does only after the
     * user confirms, and opens the new run. */
    rerun: async (runId: string) => {
      const started = (await holding(() => call("rerun", ["--item", runId]))) as { route: string };
      open(started.route);
    },
    /** Runs the action on every run in runIds with one call, which Prompting Time does after one
     * confirmation covering them all for the actions the manifest marks confirm, and says which
     * runs it acted on and which Golem refused. Rejects as one run's action does, such as for
     * a cancelled confirmation. */
    runBatch: async (action: BatchAction, runIds: string[]): Promise<BatchOutcome> => {
      const printed = await holding(() => call(action, runIds.flatMap((id) => ["--item", id])));
      // One run prints what its single action prints, and delete prints text; a refusal rejected.
      if (runIds.length === 1 || action === "delete") return { done: runIds, failed: [] };
      const outcome: BatchOutcome = { done: [], failed: [] };
      for (const result of (printed as Batch).results) {
        if ("error" in result) outcome.failed.push(result);
        else outcome.done.push(result.item);
      }
      return outcome;
    },
    /** Asks Prompting Time to start the stage the waiting run waits for, which it does only after
     * the user confirms, since judging and reflection call paid models, and shows the run. */
    continueRun: async (runId: string) => {
      const advanced = (await holding(() => call("continue", ["--item", runId]))) as { route: string };
      open(advanced.route);
    },
    /** Runs a review action on the run's pending proposal: select-candidate, save-draft,
     * reset-draft, dismiss, or promote, which Prompting Time confirms first. Reads the run again
     * after it, and also when the review changed since the page read it (exit 10). */
    reviewAction: async (action: string, runId: string, args: string[]) => {
      try {
        await holding(() => call(action, ["--item", runId, ...args]));
      } finally {
        void readPlace();
      }
    },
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
    /** Runs a chat action on the chat: chat-send with the text, chat-approve with --request and
     * --option, or chat-cancel. None runs paid work itself: each leaves the chat for the daemon,
     * which relays it to the agent. Reads the chat again after it, failed or not, and only then
     * resolves with what the action printed or rejects, so a caller sees the chat as it is now.
     * Not held like the other actions, since none opens another item. */
    chatAction: async (action: "chat-send" | "chat-approve" | "chat-cancel" | "chat-queue-edit" | "chat-queue-remove" | "chat-queue-resume" | "chat-steer", chatId: string, args: string[] = []) => {
      try {
        return await call(action, ["--item", chatId, ...args]);
      } finally {
        await readPlace();
      }
    },
    /** Cancels the run, and the stage it runs, and reads it again. */
    cancelRun: async (runId: string) => {
      try {
        await holding(() => call("cancel", ["--item", runId]));
      } finally {
        void readSidebar();
        void readPlace();
      }
    },
    /** Starts New run's settings after Prompting Time's confirmation, and opens the new run. */
    startRun: async (setup: RunSetup) => {
      const started = (await holding(() => call("create-run", [JSON.stringify(setup)]))) as { route: string };
      open(started.route);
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
    /** The selected sessions' judging token estimates, which New run's capacity hints read. */
    sessionEstimates: (ids: string[]) => call("session-estimates", ids) as Promise<SessionEstimates>,
    sendSignInCode: (provider: string, code: string) => call("sign-in-code", ["--item", provider, "--code", code]),
    cancelSignIn: (provider: string) => call("sign-in-cancel", ["--item", provider]),
    /** Hands the key to stage-key, whose process exits at once, so the key is in the process list
     * only briefly; then set-key, given no key, checks and saves the key stage-key held. The page
     * keeps no copy of it. */
    setKey: async (provider: string, key: string) => {
      const done = (await holding(async () => {
        await call("stage-key", ["--item", provider, "--key", key]);
        return call("set-key", ["--item", provider]);
      })) as { saved: string; providers: ProviderCheck };
      setState((s) => {
        s.providers = { ...done.providers, sign_in: s.providers?.sign_in ?? null };
      });
      return done.saved;
    },
    /** Runs one of the Tools actions; the write tools confirm in Prompting Time first. */
    runTool: async (action: string, args: string[]) => {
      const run = (await holdingAfter(() => call(action, args))) as ToolRun & { tool: string };
      setState((s) => {
        s.tools = { format: 1, tools: { ...(s.tools?.tools ?? {}), [action]: run } };
      });
      return run;
    },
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
