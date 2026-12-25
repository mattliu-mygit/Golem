import * as fixtures from "./fixtures";
import { CallError, createFakeHost, type FakeHost, type PageMessage } from "solid-ditto/plugin-page";
import type { AgentChoice, AgentChoices, ChatItem, ChatState, ChatSummary } from "solid-ditto/chat";
import type { ProviderCheck, SignIn } from "./actions";
import type { ChatCard, ChatDetail } from "./hillclimb/chatTypes";
import type { ExperimentCard } from "./shared/types";

type QueueItem = ChatState["queue"][number];

// A stand-in for Golem behind Ditto's fake Prompting Time (createFakeHost), for development
// (dev/index.html) and the page's tests. It answers the page's calls of the manifest's actions from
// the invented hill climbs and chats in fixtures.ts, as bin/golem would; Ditto's host refuses an
// action the manifest does not declare and a page that passes --print or --expect itself, and asks
// `confirm` before an action marked confirm, as Prompting Time does. The chat actions answer as
// eevee-chat's action does before the daemon relays it: chat-send saves the message and leaves the
// chat waiting, or queues it while a turn runs, and chat-approve, once confirmed, records the
// answer and leaves the agent working.

export interface FakeHostOptions {
  /** Changes a chat's fixture items before the page reads them, by chat ID. */
  chatItems?: Record<string, (items: ChatItem[]) => ChatItem[]>;
  /** The messages queued in a chat when the host starts, by chat ID. */
  chatQueues?: Record<string, QueueItem[]>;
  /** Prompting Time's confirmation of a confirm action; without it every confirmation is cancelled. */
  confirm?: (action: string, args: string[]) => boolean | Promise<boolean>;
  /** The route the host opens once the page is ready, as when the user opened a row; `/` unless
   * given, as Prompting Time always opens one. */
  openOnReady?: string;
  /** Keeps a sign-in waiting until `finishSignIn` or `sign-in-cancel`, as a real browser sign-in does. */
  holdSignIn?: boolean;
  /** The hill climbs the host starts with, instead of the four of fixtures.experimentCards(). */
  experiments?: ExperimentCard[];
  /** What experiment-status prints for a hill climb instead of its fixture detail. */
  experimentDetail?: (card: ExperimentCard) => unknown;
  /** What experiment-results prints for a finished hill climb instead of its fixture result. */
  experimentResults?: (card: ExperimentCard) => unknown;
  /** What experiment-calls prints for a hill climb instead of its fixture calls. */
  experimentCalls?: (card: ExperimentCard) => unknown;
  /** The agent saves each hill climb's plan before the page's first plan write, so that write is
   * refused with exit 10 as the plan revision's compare-and-swap refuses it. */
  planMovedOn?: boolean;
  /** What check-providers prints instead of fixtures.providerCheck(). */
  providerCheck?: () => ProviderCheck;
  /** The chats the host starts with, instead of the three of fixtures.chatCards(). */
  chats?: ChatCard[];
  /** What a call of action with args waits for before it runs, as a slow command keeps the page
   * waiting, or why it fails when the promise rejects; undefined runs it at once. */
  wait?: (action: string, args: string[]) => Promise<void> | undefined;
  /** Settings saved before the page opens, over what fixtures.settings() prints. */
  settings?: Record<string, unknown>;
}

/** Prompting Time passes a page at most 8 MiB of what an action prints, and none of it when the
 * action printed more. */
const OUTPUT_BYTES = 8 * 1024 * 1024;

function printedBytes(json: unknown): number {
  return new TextEncoder().encode(typeof json === "string" ? json : JSON.stringify(json)).length;
}

/** The actions prompting-time-plugin.json declares, and which of them need a confirmation. */
const DECLARED = [
  "status",
  "providers",
  "check-providers",
  "sign-in",
  "sign-in-code",
  "sign-in-cancel",
  "get-settings",
  "save-settings",
  "experiments",
  "experiment-new",
  "experiment-plan",
  "experiment-start",
  "experiment-status",
  "experiment-results",
  "experiment-calls",
  "experiment-view-add",
  "experiment-view-remove",
  "experiment-cancel",
  "experiment-resume",
  "skill-install",
  "chats",
  "chat-list",
  "chat-new",
  "chat-read",
  "chat-choices",
  "chat-choose",
  "chat-level",
  "chat-send",
  "chat-approve",
  "chat-cancel",
  "chat-queue-edit",
  "chat-queue-resume",
  "chat-queue-remove",
  "chat-delete",
  "chat-steer",
];
const CONFIRM = ["sign-in", "experiment-start", "experiment-resume", "skill-install", "chat-approve", "chat-delete", "chat-level"];

/** The models chat-choices lists for each AI, as eevee-chat reads them from its CLI. */
function modelsOf(ai: AgentChoice["ai"]): AgentChoices {
  const families: Record<AgentChoice["ai"], AgentChoices["families"]> = {
    devin: [
      {
        id: "swe-2",
        label: "SWE 2",
        options: [
          { model: "swe-2-medium", label: "SWE 2 Medium", effort: "medium", fast: false, window: 1_000_000 },
          { model: "swe-2-high", label: "SWE 2 High", effort: "high", fast: false, window: 1_000_000 },
        ],
      },
    ],
    claude: [
      {
        id: "opus",
        label: "Opus",
        options: [
          { model: "opus", label: "Opus", effort: "medium", fast: false, window: null },
          { model: "opus", label: "Opus", effort: "high", fast: false, window: null },
        ],
      },
    ],
    codex: [{ id: "gpt-5.5", label: "GPT-5.5", options: [{ model: "gpt-5.5", label: "GPT-5.5", effort: "high", fast: false, window: null }] }],
  };
  return { ai, families: families[ai], fetchedAt: "2026-12-04T19:00:00Z", stale: false };
}

/** A refusal at a confirm action's --print, as Prompting Time reports it: Golem printed reason
 * on stderr and exited 1, and the confirmation showed it. */
function refusal(reason: string): CallError {
  return new CallError(reason, { stage: "preview", exit_code: 1, stderr: `${reason}\n` });
}

/** Golem behind Ditto's fake host: `link` is what the page connects to, and the rest lets a test
 * act as Prompting Time, the daemon, or the chat's agent. */
export function createFakeGolem(options: FakeHostOptions = {}) {
  let settings: Record<string, unknown> = { ...fixtures.settings(), ...options.settings };
  let providers: ProviderCheck = { format: 1, checked_at: null, providers: [] };
  let signIn: SignIn | null = null;
  let finishSignIn: ((state: SignIn["state"]) => void) | null = null;
  /** Codes the page typed into a waiting sign-in. */
  const codes: string[] = [];
  let experiments: ExperimentCard[] = options.experiments ?? fixtures.experimentCards();
  /** Each hill climb's plan after the page saved one, with its revision, by experiment ID. */
  const plans = new Map<string, { plan: Record<string, unknown>; revision: number }>();
  let chats: ChatCard[] = options.chats ?? fixtures.chatCards();
  /** Each chat's items after the page or the agent added one, by chat ID. */
  const chatItems = new Map<string, ChatItem[]>();
  /** Each chat's queue, and whether Stop holds it, by chat ID. */
  const chatQueues = new Map<string, { queue: QueueItem[]; held: boolean }>(Object.entries(options.chatQueues ?? {}).map(([id, queue]) => [id, { queue, held: false }]));
  /** Each chat's choice and level after chat-choose or chat-level changed them, by chat ID. */
  const chatSettings = new Map<string, Pick<ChatDetail, "choice" | "level">>();
  let made = 0;
  // Golem writes each file whole (eevee-os's write_atomic): a temporary `.<name>.<6 characters>`
  // beside it, renamed over it, and Prompting Time's notice names both.
  const changed = (file: string) => queueMicrotask(() => link.send({ type: "changed", files: [file.replace(/([^/]+)$/, ".$1.Ab12Cd"), file] }));

  function flag(args: string[], name: string): string {
    const at = args.indexOf(name);
    if (at < 0 || !args[at + 1]) throw new Error(`${name} is required`);
    return args[at + 1];
  }
  const item = (args: string[]) => flag(args, "--item");
  function experimentOf(id: string): ExperimentCard {
    const found = experiments.find((card) => card.experiment_id === id);
    if (!found) throw refusal(`There is no experiment ${id}.`);
    return found;
  }
  const planOf = (card: ExperimentCard) => plans.get(card.experiment_id) ?? { plan: fixtures.experimentPlan(card), revision: 1 };
  /** Refused with exit 10, as crates/golem/src/experiments/actions.rs refuses a plan write or
   * start whose --revision isn't the plan's revision. */
  function checkRevision(card: ExperimentCard, args: string[], stage: "preview" | "run") {
    const current = planOf(card).revision;
    if (Number(flag(args, "--revision")) === current) return;
    const reason = `Experiment ${card.experiment_id} plan revision conflict: expected ${flag(args, "--revision")}, current ${current}. Read the experiment again and retry.`;
    throw new CallError(reason, { stage, exit_code: 10, stderr: `${reason}\n` });
  }
  function moveExperiment(id: string, status: ExperimentCard["status"]) {
    experiments = experiments.map((card) => (card.experiment_id === id ? { ...card, status } : card));
    changed("runs-changed");
    return { format: 1, experiment_id: id, status, route: `/hillclimbs/${id}` };
  }

  function chatOf(id: string): ChatCard {
    const found = chats.find((card) => card.chat_id === id);
    if (!found) throw new CallError(`There is no chat ${id}.`, { stage: "run", exit_code: 1, stderr: `There is no chat ${id}.\n` });
    return found;
  }
  const itemsOf = (card: ChatCard) => chatItems.get(card.chat_id) ?? (options.chatItems?.[card.chat_id] ?? ((items: ChatItem[]) => items))(fixtures.chatItems(card));
  const queueOf = (card: ChatCard) => chatQueues.get(card.chat_id) ?? { queue: [], held: false };
  /** The model the settings give `harness`'s chats, as crates/golem/src/chat/spec.rs's
   * `default_model` does: chat_harness_model, on the chat agent the settings choose. */
  const settingsModel = (harness: string): string | null => {
    const chosen = String(settings.chat_harness || "devin");
    const model = String(settings.chat_harness_model ?? "").trim();
    return chosen === harness && (harness === "devin" || harness === "cursor") && model ? model : null;
  };
  const detailOf = (card: ChatCard): ChatDetail => {
    const detail = { ...fixtures.chatDetail(card, itemsOf(card), queueOf(card).queue, queueOf(card).held), ...chatSettings.get(card.chat_id) };
    return { ...detail, default_model: detail.choice ? settingsModel(detail.choice.ai) : null };
  };
  /** The chat as chat-list lists it, its last activity its newest item's time, else when it was made. */
  function summaryOf(card: ChatCard): ChatSummary {
    const detail = detailOf(card);
    const times = detail.chat.items.flatMap((entry) => ("at" in entry && typeof entry.at === "number" ? [entry.at] : "started_at" in entry && typeof entry.started_at === "number" ? [entry.started_at] : []));
    const started = Date.parse(card.created_at);
    return {
      id: card.chat_id,
      title: card.title || "Golem's Hill climbs chat",
      started_at: started,
      last_at: Math.max(started, ...times),
      ai: detail.choice?.ai ?? null,
      model: detail.choice?.model ?? null,
      status: card.status,
      messages: detail.chat.items.filter((entry) => entry.kind === "user").length,
    };
  }
  /** Saves the chat's items, status, and queue, as the action and then the daemon write them,
   * reports the change as Golem's runs-changed file does, and prints the chat, as each action does. */
  function moveChat(card: ChatCard, items: ChatItem[], status: ChatCard["status"], queue = queueOf(card), title = card.title) {
    chatItems.set(card.chat_id, items);
    chatQueues.set(card.chat_id, queue);
    chats = chats.map((chat) => (chat.chat_id === card.chat_id ? { ...chat, status, title } : chat));
    changed("runs-changed");
    return detailOf(chatOf(card.chat_id));
  }
  const refuse = (reason: string) => new CallError(reason, { stage: "run", exit_code: 1, stderr: `${reason}\n` });
  /** The chat whole, or with --limit (default 80, at most 500), --before, or --after a window of its
   * items with their seqs, as chat-read prints it (eevee-chat's Window::range). */
  function windowOf(detail: ChatDetail, args: string[]): ChatDetail {
    const number = (name: string) => (args.includes(name) ? Number(flag(args, name)) : null);
    const [limit, before, after] = [number("--limit"), number("--before"), number("--after")];
    if (limit === null && before === null && after === null) return detail;
    const most = Math.min(limit ?? 80, 500);
    if (most < 1) throw refuse("a window of a chat holds at least 1 item");
    if (before !== null && after !== null) throw refuse("a window of a chat is read before a seq or after one, not both");
    const total = detail.chat.items.length;
    const end = after !== null ? Math.min(after + 1 + most, total) : Math.min(before ?? total, total);
    const start = after !== null ? Math.min(after + 1, total) : Math.max(0, end - most);
    const items = detail.chat.items.slice(start, end);
    return { ...detail, chat: { ...detail.chat, items, first_seq: start, has_older: start > 0, has_newer: end < total, total } };
  }
  /** The approval or question `request` the chat waits on, as chat-approve's --print checks it,
   * with an option the approval offers. */
  function waitingOn(card: ChatCard, request: string, args: string[]): ChatItem {
    const asked = itemsOf(card).find((entry) => entry.id === request);
    if (!asked || (asked.kind !== "approval" && asked.kind !== "question") || asked.status !== "waiting" || card.status !== "needs_you") throw refusal(`no waiting approval or question ${request}`);
    if (asked.kind === "approval" && !asked.options.some((offered) => offered.option_id === flag(args, "--option"))) throw refusal(`${flag(args, "--option")} isn't one of its options`);
    return asked;
  }

  /** A confirm action's --print, before Prompting Time asks: what the action refuses there, then
   * the user's answer. */
  async function preview(action: string, args: string[]): Promise<boolean> {
    // Only a held call waits, so the others keep their timing.
    await options.wait?.(action, args);
    if (action === "experiment-start") {
      const card = experimentOf(item(args));
      if (card.status !== "draft") throw refusal(`Experiment ${card.experiment_id} is ${card.status}; only a draft starts.`);
      checkRevision(card, args, "preview");
    }
    if (action === "experiment-resume") {
      const card = experimentOf(item(args));
      if (card.status !== "failed" && card.status !== "cancelled") throw refusal(`Experiment ${card.experiment_id} is ${card.status}; only a failed or cancelled experiment resumes.`);
    }
    if (action === "skill-install") {
      const card = experimentOf(item(args));
      if (card.status !== "done") throw refusal(`Experiment ${card.experiment_id} is ${card.status}; only a finished experiment's arm installs.`);
    }
    if (action === "chat-delete") chatOf(item(args));
    if (action === "chat-level" && detailOf(chatOf(item(args))).level === null) throw refusal(`Chat ${item(args)} runs ${chatOf(item(args)).harness}, whose level Golem doesn't change.`);
    if (action === "chat-approve") waitingOn(chatOf(item(args)), flag(args, "--request"), args);
    return (await options.confirm?.(action, args)) ?? false;
  }

  /** What bin/golem prints for action, as Prompting Time passes it to the page: none of it when
   * it printed more than 8 MiB. */
  async function printed(action: string, args: string[]): Promise<unknown> {
    if (options.planMovedOn && action === "experiment-plan" && args.includes("--revision") && !plans.has(item(args))) {
      const card = experimentOf(item(args));
      plans.set(card.experiment_id, { plan: fixtures.experimentPlan(card), revision: 2 });
    }
    if (!CONFIRM.includes(action)) await options.wait?.(action, args);
    const json = await run(action, args);
    if (printedBytes(json) <= OUTPUT_BYTES) return json;
    const reason = `${action}'s output was larger than 8 MiB, the most Prompting Time passes to a page, so none of it was sent.`;
    throw new CallError(reason, { stage: "run", truncated: true });
  }

  async function run(action: string, args: string[]): Promise<unknown> {
    switch (action) {
      case "providers":
        return { ...providers, sign_in: signIn };
      case "check-providers":
        providers = options.providerCheck ? options.providerCheck() : fixtures.providerCheck();
        return providers;
      case "sign-in": {
        const provider = item(args);
        signIn = args.includes("--device-auth")
          ? { provider, state: "waiting", started_at: "2026-11-26T18:00:00+00:00", link: "https://auth.openai.com/codex/device", device_code: "BUT6-0M8K4", asks_for_code: false, message: null }
          : { provider, state: "waiting", started_at: "2026-11-26T18:00:00+00:00", link: `https://${provider}.example/sign-in`, device_code: null, asks_for_code: true, message: null };
        changed("sign-in.json");
        const state = options.holdSignIn ? await new Promise<SignIn["state"]>((resolve) => (finishSignIn = resolve)) : "signed_in";
        signIn = { ...signIn, state };
        providers = fixtures.providerCheck();
        if (state === "signed_in") providers.providers = providers.providers.map((p) => (p.id === provider ? { ...p, state: "signed_in", detail: null } : p));
        return { format: 1, sign_in: signIn, providers };
      }
      case "sign-in-code":
        if (signIn?.state !== "waiting") throw new Error("No sign-in is waiting for a code.");
        codes.push(flag(args, "--code"));
        return { format: 1, sent: true };
      case "sign-in-cancel":
        finishSignIn?.("cancelled");
        return { format: 1, cancelling: true };
      case "experiments":
        return { format: 1, experiments };
      case "experiment-status": {
        const card = experimentOf(item(args));
        if (options.experimentDetail) return options.experimentDetail(card);
        const { plan, revision } = planOf(card);
        return fixtures.experiment(card, plan, revision);
      }
      case "experiment-plan": {
        const card = experimentOf(item(args));
        const current = planOf(card);
        if (!args.includes("--revision")) return fixtures.experimentPlanView(card, current.plan, current.revision);
        checkRevision(card, args, "run");
        const plan = JSON.parse(args[args.length - 1]) as Record<string, unknown>;
        plans.set(card.experiment_id, { plan, revision: current.revision + 1 });
        changed("runs-changed");
        return fixtures.experimentPlanView(card, plan, current.revision + 1);
      }
      case "experiment-start":
        return moveExperiment(item(args), "pilot");
      case "experiment-cancel":
        experimentOf(item(args));
        return moveExperiment(item(args), "cancelled");
      case "experiment-resume":
        return moveExperiment(item(args), "pilot");
      case "experiment-results": {
        const card = experimentOf(item(args));
        if (card.status !== "done") throw refusal(`Experiment ${card.experiment_id} is ${card.status}; it has no result yet.`);
        return options.experimentResults ? options.experimentResults(card) : fixtures.experimentResults(card);
      }
      case "experiment-calls": {
        const card = experimentOf(item(args));
        return options.experimentCalls ? options.experimentCalls(card) : fixtures.experimentCalls(card);
      }
      case "skill-install": {
        const name = flag(args, "--name");
        const dir = `/Users/me/.claude/skills/${name}`;
        const backup = `/Users/me/.claude/skill-backups/2026-12-04-before-${flag(args, "--label")}/${name}`;
        return { format: 1, experiment_id: item(args), arm: flag(args, "--arm"), skill: `${dir}/SKILL.md`, backup, undo: `rm -rf '${dir}' && cp -R '${backup}' '${dir}'` };
      }
      case "chats":
        return { format: 1, chats };
      case "chat-list": {
        // Newest activity first, a page of --limit, with --query matching titles, as eevee-chat lists them.
        const query = args.includes("--query") ? flag(args, "--query").toLowerCase() : "";
        const limit = args.includes("--limit") ? Number(flag(args, "--limit")) : 50;
        const before = args.includes("--before") ? Number(flag(args, "--before")) : Infinity;
        const listed = chats
          .map(summaryOf)
          .filter((chat) => (chat.title ?? "").toLowerCase().includes(query))
          .sort((one, two) => two.last_at - one.last_at)
          .filter((chat) => chat.last_at < before);
        const page = listed.slice(0, limit);
        return { chats: page, next: listed.length > limit ? String(page[page.length - 1].last_at) : null };
      }
      case "chat-choices":
        return modelsOf(args[0] as AgentChoice["ai"]);
      case "chat-choose": {
        const card = chatOf(item(args));
        const choice = JSON.parse(args[args.length - 1]) as AgentChoice;
        const was = detailOf(card);
        if (was.choice?.ai !== choice.ai) throw refuse(`this chat runs ${card.harness}; start a new chat to run ${choice.ai}`);
        chatSettings.set(card.chat_id, { choice, level: was.level });
        changed("runs-changed");
        return detailOf(card);
      }
      case "chat-level": {
        const card = chatOf(item(args));
        const level = args[args.length - 1] as "full" | "ask";
        chatSettings.set(card.chat_id, { choice: detailOf(card).choice, level });
        settings = { ...settings, chat_level: level };
        changed("runs-changed");
        return detailOf(card);
      }
      case "chat-new": {
        const chat_id = `chat-0000new${++made}`;
        const ai = args.includes("--ai") ? flag(args, "--ai") : String(settings.chat_harness || "devin");
        chats = [{ chat_id, created_at: "2026-12-04T20:00:00+00:00", harness: ai, status: "idle", title: "", experiments: [] }, ...chats];
        chatItems.set(chat_id, []);
        // As chat-new does: a new chat starts on the settings' model by name.
        const model = settingsModel(ai);
        if (model && ai !== "cursor") chatSettings.set(chat_id, { choice: { ai: ai as AgentChoice["ai"], model }, level: detailOf(chatOf(chat_id)).level });
        changed("runs-changed");
        return detailOf(chatOf(chat_id));
      }
      case "chat-read":
        return windowOf(detailOf(chatOf(item(args))), args);
      case "chat-send": {
        // As the action does: the user's message waits for the daemon, or joins the queue while a
        // turn waits or runs.
        const card = chatOf(item(args));
        const text = args[args.length - 1];
        const { queue, held } = queueOf(card);
        if (card.status !== "idle" || held) return moveChat(card, itemsOf(card), card.status, { queue: [...queue, { id: `q-${queue.length + 1}`, text }], held });
        return moveChat(card, [...itemsOf(card), { kind: "user", id: `u-${itemsOf(card).length + 1}`, text, at: Date.parse("2026-12-04T20:01:00+00:00") }], "waiting", undefined, card.title || text);
      }
      case "chat-approve": {
        // Prompting Time confirmed it above: the answer goes, and the agent works on.
        const card = chatOf(item(args));
        const asked = waitingOn(card, flag(args, "--request"), args);
        const answer = args.includes("--option") ? flag(args, "--option") : null;
        return moveChat(
          card,
          itemsOf(card).map((entry) => (entry.id === asked.id && entry.kind === "approval" ? { ...entry, status: "answered" as const, answer } : entry)),
          "running",
        );
      }
      case "chat-cancel": {
        const card = chatOf(item(args));
        return moveChat(card, itemsOf(card), card.status === "idle" ? "idle" : "stopping", { ...queueOf(card), held: card.status !== "idle" });
      }
      case "chat-delete": {
        // As the action does: the chat goes, and its hill climbs stay, no longer linked to it.
        const card = chatOf(item(args));
        chats = chats.filter((chat) => chat !== card);
        chatItems.delete(card.chat_id);
        changed("runs-changed");
        return `Deleted ${card.chat_id}.`;
      }
      case "chat-queue-resume": {
        const card = chatOf(item(args));
        return moveChat(card, itemsOf(card), card.status, { ...queueOf(card), held: false });
      }
      case "chat-queue-remove":
      case "chat-queue-edit":
      case "chat-steer": {
        // A queued message leaves the queue: removed, or (for steer) run next; steer also takes text.
        const card = chatOf(item(args));
        const { queue } = queueOf(card);
        const named = args.includes("--queue") ? flag(args, "--queue") : null;
        const queued = named === null ? null : queue.find((entry) => entry.id === named);
        if (named !== null && !queued) throw refuse(`Chat ${card.chat_id} has no queued message ${named}; it was sent or removed.`);
        if (action === "chat-queue-edit") return moveChat(card, itemsOf(card), card.status, { queue: queue.map((entry) => (entry === queued ? { ...entry, text: args.at(-1)! } : entry)), held: false });
        const rest = queue.filter((entry) => entry !== queued);
        if (action === "chat-queue-remove") return moveChat(card, itemsOf(card), card.status, { queue: rest, held: queueOf(card).held });
        const text = queued?.text ?? args.at(-1)!;
        if (card.status !== "idle") return moveChat(card, itemsOf(card), "stopping", { queue: [{ id: queued?.id ?? `q-${queue.length + 1}`, text }, ...rest], held: false });
        return moveChat(card, [...itemsOf(card), { kind: "user", id: `u-${itemsOf(card).length + 1}`, text, at: Date.parse("2026-12-04T20:01:00+00:00") }], "waiting", { queue: rest, held: false });
      }
      case "get-settings":
        return settings;
      case "save-settings": {
        // Some of the checks Golem makes (the schema and crates/golem/src/settings.rs), refused as it
        // does.
        const changes = JSON.parse(args[0]) as Record<string, unknown>;
        const refuse = (reason: string) => new CallError(reason, { stage: "run", exit_code: 2, stderr: `Configuration error: ${reason}\n` });
        for (const key of ["otel_export", "otel_export_content"])
          if (key in changes && changes[key] !== "off" && changes[key] !== "on") throw refuse(`${key}: ${JSON.stringify(changes[key])} is not one of "off" or "on"`);
        if (typeof changes.sandbox_runtime === "string" && changes.sandbox_runtime.startsWith("/no/such/"))
          throw refuse(`sandbox_runtime names ${changes.sandbox_runtime}, which is not a file`);
        settings = { ...settings, ...changes };
        // Saving ask makes every chat at full ask, as crates/golem/src/chat/actions.rs does.
        if (changes.chat_level === "ask")
          for (const card of chats) if (detailOf(card).level === "full") chatSettings.set(card.chat_id, { choice: detailOf(card).choice, level: "ask" });
        changed("settings.toml");
        return settings;
      }
      default:
        throw new Error(`The fake host does not run ${action}.`);
    }
  }

  const link: FakeHost = createFakeHost({
    actions: Object.fromEntries(DECLARED.map((action) => [action, (args: string[]) => printed(action, args)])),
    confirm: preview,
    confirmActions: CONFIRM,
    openOnReady: options.openOnReady ?? "/",
  });

  return {
    link,
    /** Every message the page sent that fits the protocol, in order. */
    received: link.calls as readonly PageMessage[],
    codes,
    open: (route: string) => link.send({ type: "open", route }),
    changed: (files: string[] | null) => link.send({ type: "changed", files }),
    /** Saves a hill climb's plan at its next revision, as the chat's agent does with experiment-plan. */
    agentSavesPlan: (experimentId: string, plan: Record<string, unknown>) => {
      const card = experimentOf(experimentId);
      plans.set(experimentId, { plan, revision: planOf(card).revision + 1 });
      changed("runs-changed");
    },
    /** Ends a held sign-in as the browser sign-in finishing would. */
    finishSignIn: () => finishSignIn?.("signed_in"),
    /** The calls the page made, as action and arguments. */
    calls: () => link.calls.flatMap((message) => (message.type === "call" ? [[message.action, ...message.args]] : [])),
  };
}
