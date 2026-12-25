import { createSignal, createStore, reconcile, snapshot } from "solid-js";
import { connectHost, createReader, type HostLink } from "solid-ditto/plugin-page";
import type { ProviderCheck, Settings } from "./actions";
import type { AgentChoices, Ai, ChatItem, ChatList as ChatPage } from "solid-ditto/chat";
import type { ChatDetail, ChatList, NewChat } from "./hillclimb/chatTypes";
import type { Experiment, ExperimentCallList, ExperimentCard, ExperimentList, ExperimentPlan, ExperimentResults } from "./shared/types";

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

/** How many of a chat's items one chat-read brings: the newest, and each older window the user
 * asks for. Prompting Time's own timeline draws 80 at first. */
export const CHAT_WINDOW = 80;

type ChatShown = ChatDetail["chat"];

/**
 * The chat to show: `head`'s status, queue, and context, with the items of `held`, the chat as
 * shown, and of each of `windows` read since put in at their seqs, a window's item replacing the
 * one held at its seq, since an item keeps its seq as it changes. It holds the run of seqs that
 * ends at the newest item any of them holds, so nothing between shows missing: held items 0–159
 * and a newest window of 170–249 show only 170–249, with older ones to read.
 */
export function joinChat(head: ChatShown, held: ChatShown | null, windows: ChatShown[]): ChatShown {
  const parts = held ? [held, ...windows] : windows;
  const bySeq = new Map<number, ChatItem>();
  for (const part of parts) part.items.forEach((item, at) => bySeq.set((part.first_seq ?? 0) + at, item));
  const end = Math.max(0, ...parts.map((part) => (part.first_seq ?? 0) + part.items.length));
  let first = end;
  while (bySeq.has(first - 1)) first--;
  const total = Math.max(end, ...parts.map((part) => part.total ?? 0));
  const items = Array.from({ length: end - first }, (_, at) => bySeq.get(first + at)!);
  return { ...head, items, first_seq: first, has_older: first > 0, has_newer: end < total, total };
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** What a change notice makes the page read: `all`, everything the route and the sidebar show;
 * else the run database's change (`runs`, Golem's runs-changed file, which every write to the
 * database touches) and the hill climbs whose folders changed (`experiments`). */
export interface Changes {
  all: boolean;
  runs: boolean;
  experiments: Set<string>;
}

/** What a change to `files` in Golem's state folder makes the page read again: the run database
 * for runs-changed, a hill climb for a file in its folder or its archive; nothing for what the
 * page doesn't show (the chat agent's working folders, eevee's transcripts and Devin's data in
 * chats/, locks, confirmation requests, the provider owner id, and a run database kept in the
 * state folder, whose writes touch runs-changed too); everything for settings, provider checks,
 * sign-ins, any other file, and an unknown change. A temporary file Golem writes one through
 * counts as that file. */
export function readsFor(files: readonly string[] | null): Changes {
  const all = { all: true, runs: true, experiments: new Set<string>() };
  if (files === null || files.length === 0) return all;
  const changes: Changes = { all: false, runs: false, experiments: new Set() };
  const quiet = (file: string) =>
    /^(chat-work|chats|locks)\//.test(file) || /^(run\.lock|provider-owner)(\/|$)/.test(file) || /^[^/]+-request\.json$/.test(file) || file.startsWith("runs.db");
  for (const written of files) {
    // Golem writes a file whole through `.<name>.<6 characters>` beside it (eevee-os's
    // write_atomic), which the notice names too: it stands for the file.
    const file = written.replace(/(^|\/)\.([^/]+)\.[A-Za-z0-9]{6}$/, "$1$2");
    const folder = /^experiments\/([^/]+)\//.exec(file) ?? /^archives\/([^/]+?)\.tar\.xz/.exec(file);
    if (file === "runs-changed") changes.runs = true;
    else if (folder) changes.experiments.add(folder[1]);
    else if (!quiet(file)) return all;
  }
  return changes;
}

/** The statuses a hill climb leaves only through an action the user confirms on this page
 * (experiment-resume, skill-install), which reads the route again after it. */
const ENDED = new Set<Experiment["status"]>(["done", "failed", "cancelled"]);

/**
 * The page's state, read from Golem through the host with page protocol 2 (Ditto's connectHost):
 * each read calls one of the manifest's actions and returns a promise that settles with what it
 * printed, or rejects with a CallError: Golem's reason from its stderr when it refused, else the
 * host's message. The page shows the route Prompting Time opens, starting at the hill climbs,
 * and reads again what files changed in Golem's state folder can change (`readsFor`).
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
  // The open route, kept beside the store, which applies a change only at its next flush, so reads
  // that finish after the user moved on are dropped.
  let route = "/";
  /** Whether Prompting Time has opened a route yet; the page reads nothing before it does. */
  let opened = false;
  let chatShown: string | null = null;
  /** The `--before` of each older window of the open chat the user read, oldest last, which each
   * read of the chat reads again, as eevee-chat's windows are refreshed. */
  let chatBefores: number[] = [];
  /** The hill climb a chat shows beside it: the one the user picked while the chat links it, else
   * its newest, or null when it has none. */
  const shownIn = (chat: ChatDetail): string | null => (chatShown !== null && chat.experiments.includes(chatShown) ? chatShown : (chat.experiments[0] ?? null));

  // Prompting Time's theme reaches Ditto's applyTheme, connectHost's default.
  const host = connectHost(link, {
    open: (next) => open(next),
    changed: (files) => {
      const changes = readsFor(files);
      if (changes.all) readAll();
      else if (changes.runs || changes.experiments.size > 0) void readPlace(changes);
    },
  });
  const call = (action: string, args: string[] = []): Promise<unknown> => host.call(action, args);
  // Reads go through the reader, which runs one read of an action with given arguments at a time
  // and runs it once more after when asked meanwhile, so a burst of changes doesn't pile up reads.
  // Actions that change something go through call.
  const reader = createReader(host);
  const read = (action: string, args: string[] = []): Promise<unknown> => reader.read(action, args);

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
    return (read("providers") as Promise<ProviderCheck>).then(
      (providers) =>
        setState((s) => {
          showProviders(s, providers);
        }),
      (error) => placeOf(asked).kind === "providers" && failed(asked, error),
    );
  }

  /** Shows `providers`, reconciled by id into those shown, so each provider's row keeps its
   * elements, and a button the user is about to press stays the same button, as checks and reads
   * replace the check. */
  function showProviders(s: PageState, providers: ProviderCheck) {
    if (s.providers) reconcile(providers, "id")(s.providers);
    else s.providers = providers;
  }

  /** The hill climb read last, with its experiment-status as printed, so a notice that leaves its
   * status as it was reads neither its plan nor its result again. */
  let lastClimb: { id: string; status: string; climb: HillClimb } | null = null;
  /** The ids of the hill climbs the open chat's climb chart was read for, and whether one of them
   * hadn't ended then. */
  let climbRead: { ids: string; running: boolean } | null = null;

  /** Whether `changes` can change hill climb `experimentId`: a file in its folder did, or the run
   * database changed while it hadn't ended when last read. A change that only the run database
   * shows can't move an ended hill climb (ENDED); if something other than this page's confirmed
   * actions ever resumes one, its notice must say which (a file in its folder) for the page to see it. */
  const mayChange = (experimentId: string, changes: Changes) =>
    changes.all || changes.experiments.has(experimentId) || (changes.runs && !(lastClimb?.id === experimentId && ENDED.has(lastClimb.climb.detail.status)));

  /** Reads what the route shows, on Providers the sidebar's provider check: all of it, or after a
   * change notice only what `changes` can change. A read that lands after the route changed, or
   * after a newer read landed, is dropped. */
  async function readPlace(changes: Changes = readsFor(null)) {
    const asked = route;
    const place = placeOf(asked);
    const number = placeReads.next();
    const current = () => route === asked && placeReads.newest(number);
    try {
      if (place.kind === "hillclimbs") {
        const [experiments, chats] = await Promise.all([read("experiments") as Promise<ExperimentList>, read("chats") as Promise<ChatList>]);
        if (current())
          setState((s) => {
            s.experiments = experiments;
            s.chats = chats;
            s.loadError = null;
          });
      } else if (place.kind === "hillclimb") {
        if (!mayChange(place.experimentId, changes)) return;
        const experiment = await readHillClimb(place.experimentId, changes);
        if (current())
          setState((s) => {
            showExperiment(s, experiment);
            s.loadError = null;
          });
      } else if (place.kind === "chat") {
        // Only the run database holds the chat; a file in the folder of a hill climb the shown chat
        // links changes only the panel beside it, so the chat as shown stands.
        const drawn = state.chat?.chat_id === place.chatId ? state.chat : null;
        if (!changes.runs && !drawn?.experiments.some((id) => changes.experiments.has(id))) return;
        let chat: ChatDetail;
        if (changes.runs || !drawn) {
          // The chat shows as soon as chat-read replies; the hill climb beside it is read after, and
          // a failure there shows in the panel, so it doesn't hold back the conversation.
          // The newest CHAT_WINDOW items, and each older window the user read, by its --before.
          const args = ["--item", place.chatId, "--limit", String(CHAT_WINDOW)];
          const windows = [args, ...chatBefores.map((before) => [...args, "--before", String(before)])];
          const [newest, ...older] = (await Promise.all(windows.map((each) => read("chat-read", each)))) as ChatDetail[];
          chat = newest;
          if (!current()) return;
          setState((s) => {
            // Reconciled into the shown chat, so the items that didn't change keep their elements,
            // and an approval card the user is answering stays as it is, while the agent writes.
            const held = s.chat?.chat_id === chat.chat_id ? snapshot(s.chat.chat) : null;
            const shown = { ...chat, chat: joinChat(chat.chat, held, [...older.map((each) => each.chat), chat.chat]) };
            if (held) reconcile(shown, "id")(s.chat!);
            else s.chat = shown;
            s.loadError = null;
          });
        } else chat = drawn;
        const shown = shownIn(chat);
        const readShown = shown !== null && (mayChange(shown, changes) || lastClimb?.id !== shown);
        // The climb chart's cards change when the chat links another hill climb, or while one hasn't ended.
        const ids = chat.experiments.join(" ");
        const readClimb = chat.experiments.length > 1 && (changes.all || climbRead?.ids !== ids || climbRead.running || chat.experiments.some((id) => changes.experiments.has(id)));
        if (!readShown && !readClimb && (shown !== null || chat.experiments.length > 1)) return;
        try {
          const [experiment, listed] = await Promise.all([
            readShown ? readHillClimb(shown, changes) : null,
            readClimb ? (read("experiments") as Promise<ExperimentList>) : null,
          ]);
          const linked = new Set(chat.experiments);
          const climb = (listed?.experiments ?? []).filter((card) => linked.has(card.experiment_id)).reverse();
          if (current()) {
            // Recorded only when it lands, so a read the route dropped can't stand for the chart shown.
            if (listed) climbRead = { ids, running: climb.some((card) => !ENDED.has(card.status)) };
            setState((s) => {
              // Dropped when the user picked another hill climb while this one was read.
              if (readShown && shownIn(chat) === shown) showExperiment(s, experiment);
              if (shown === null) s.experiment = null;
              if (readClimb || chat.experiments.length <= 1) s.chatClimb = climb;
              s.chatPanelError = null;
            });
          }
        } catch (error) {
          if (current())
            setState((s) => {
              s.chatPanelError = message(error);
            });
        }
      } else if (place.kind === "providers") {
        if (changes.all) await readSidebar();
      } else if (place.kind === "settings") {
        if (!changes.all) return;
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

  /** Shows `experiment`: reconciled into the hill climb shown when it's the same one, so what
   * didn't change keeps its elements, and a result of thousands of rows isn't drawn again whole
   * at every change; else in its place. */
  function showExperiment(s: PageState, experiment: HillClimb | null) {
    if (experiment !== null && s.experiment?.detail.experiment_id === experiment.detail.experiment_id) reconcile(experiment, "id")(s.experiment);
    else s.experiment = experiment;
  }

  /** One hill climb: experiment-status, and with it a draft's plan with the problems that keep it
   * from starting, and, once the experiment has a comparison, its result with the accept decision
   * and most-disagreed items. After a notice that changed only the run database, a status as it
   * was last read keeps the plan and result read with it, since every call, plan revision, and
   * event moves the status. */
  async function readHillClimb(experimentId: string, changes: Changes): Promise<HillClimb> {
    const item = ["--item", experimentId];
    const detail = (await read("experiment-status", item)) as Experiment;
    const status = JSON.stringify(detail);
    const kept = !changes.all && !changes.experiments.has(experimentId) && lastClimb?.id === experimentId && lastClimb.status === status;
    if (kept) return lastClimb!.climb;
    const [plan, results] = await Promise.all([
      detail.status === "draft" ? (read("experiment-plan", item) as Promise<ExperimentPlan>) : null,
      detail.comparison ? (read("experiment-results", item) as Promise<ExperimentResults>) : null,
    ]);
    const climb = { detail, plan, results };
    lastClimb = { id: experimentId, status, climb };
    return climb;
  }

  async function readSettings(): Promise<Settings> {
    const settings = await read("get-settings");
    if (typeof settings !== "object" || settings === null || Array.isArray(settings)) throw new Error("Golem didn't print its settings as JSON.");
    return settings as Settings;
  }

  /** Reads the sidebar and what the route shows; on Providers, what the route shows is the sidebar's. */
  function readAll() {
    if (placeOf(route).kind !== "providers") void readSidebar();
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

  /** Shows `next`. Prompting Time opens the route the user opened right after ready, and the first
   * open reads the sidebar with it; a later one reads only what the route shows, since changes read
   * the sidebar again. Opening the route already shown reads nothing. */
  function open(next: string) {
    if (release !== undefined) holdFor(HOLD_MS);
    if (opened && next === route) return;
    const first = !opened;
    opened = true;
    route = next;
    chatShown = null;
    chatBefores = [];
    // What the last route read: the new one reads its hill climb and climb chart afresh.
    lastClimb = null;
    climbRead = null;
    setState((s) => {
      s.route = next;
      s.chatShown = null;
      s.experiment = null;
      s.chat = null;
      s.chatPanelError = null;
      s.loadError = null;
    });
    if (first) readAll();
    else void readPlace();
  }

  return {
    state,
    place: () => placeOf(state.route),
    /** Tells the host the page listens; the route it opens next says what to read. */
    ready: () => host.ready(),
    open,
    /** Reads the open tab again. */
    refresh: readAll,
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
    /** Every call the hill climb recorded (experiment-calls), which its result's Run fold charts. */
    experimentCalls: (experimentId: string) => read("experiment-calls", ["--item", experimentId]) as Promise<ExperimentCallList>,
    /** Reads the CHAT_WINDOW items of the open chat before those shown and shows them above;
     * each read of the chat after reads them again. Rejects when the read fails. */
    loadOlderChat: async () => {
      const shown = state.chat;
      const before = shown?.chat.first_seq;
      if (!shown?.chat.has_older || before === undefined) return;
      const asked = route;
      const args = ["--item", shown.chat_id, "--limit", String(CHAT_WINDOW), "--before", String(before)];
      const older = (await read("chat-read", args)) as ChatDetail;
      if (route !== asked) return;
      if (!chatBefores.includes(before)) chatBefores = [...chatBefores, before];
      setState((s) => {
        if (s.chat?.chat_id !== older.chat_id) return;
        const held = snapshot(s.chat.chat);
        reconcile(joinChat(held, held, [older.chat]), "id")(s.chat.chat);
      });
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
    /** Starts a chat with the orchestrator agent and opens it: with the agent the settings choose,
     * or with `ai` at its default model, as the chat's picker starts one on another AI. */
    newChat: async (ai?: Ai) => {
      const made = (await holding(() => call("chat-new", ai ? ["--ai", ai] : []))) as NewChat;
      open(`/hillclimbs/chat/${encodeURIComponent(made.chat_id)}`);
    },
    /** A page of the chats for the chat's history, newest activity first: those whose title holds
     * `query`, after the cursor `before`. */
    chatList: (query: string, before: string | null) =>
      read("chat-list", [...(query ? ["--query", query] : []), ...(before ? ["--before", before] : [])]) as Promise<ChatPage>,
    /** The models `ai` offers the chat's picker; `refresh` reads them from its CLI now. */
    chatChoices: (ai: Ai, refresh: boolean) => call("chat-choices", [ai, ...(refresh ? ["--refresh"] : [])]) as Promise<AgentChoices>,
    /** Switches how the chat's agent runs, from its next message: to full through chat-level, which
     * Prompting Time confirms, and to ask at once through save-settings, which makes every chat
     * ask. Both set chat_level too. Reads the chat again after it, failed or not. */
    chatLevel: async (chatId: string, level: "full" | "ask") => {
      try {
        if (level === "full") await call("chat-level", ["--item", chatId, "full"]);
        else await call("save-settings", [JSON.stringify({ chat_level: "ask" })]);
      } finally {
        await readPlace();
      }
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
    chatAction: async (action: "chat-send" | "chat-approve" | "chat-cancel" | "chat-choose" | "chat-queue-edit" | "chat-queue-remove" | "chat-queue-resume" | "chat-steer", chatId: string, args: string[] = []) => {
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
        showProviders(s, { ...done.providers, sign_in: done.sign_in });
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
          showProviders(s, { ...providers, sign_in: s.providers?.sign_in ?? null });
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
      host.close();
      clearTimeout(release);
    },
  };
}
