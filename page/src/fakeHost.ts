import * as fixtures from "./fixtures";
import {
  CallError,
  PROTOCOL_VERSION,
  readPageMessage,
  type Card,
  type HostMessage,
  type HostUpdate,
  type PageMessage,
  type ProviderCheck,
  type SessionList,
  type SignIn,
  type ToolRun,
} from "./protocol";
import type { ChatCard, ChatItem } from "./hillclimb/chatTypes";
import type { ExperimentCard } from "./shared/types";

// A stand-in for Prompting Time, for development (dev/index.html) and the page's tests. It answers
// the page's calls of the manifest's actions from the invented runs in fixtures.ts, as bin/golem
// would: an action marked confirm asks `confirm` first, as Prompting Time's confirmation does. The
// chat actions answer as the action does before the daemon relays it: chat-send saves the message
// and leaves the chat waiting, chat-approve saves the answer and leaves the agent working. It
// refuses an action the manifest does not declare and a page that passes --print or --expect
// itself, as Prompting Time does.

export interface FakeHostOptions {
  /** Changes a chat's fixture items before the page reads them, by chat ID. */
  chatItems?: Record<string, (items: ChatItem[]) => ChatItem[]>;
  /** The runs the host starts with, instead of the four of fixtures.cards(). */
  runs?: Card[];
  /** Prompting Time's confirmation of a confirm action; without it every confirmation is cancelled. */
  confirm?: (action: string, args: string[]) => boolean | Promise<boolean>;
  /** The route the host opens once the page is ready, as when the user opened a row. */
  openOnReady?: string;
  /** Keeps a sign-in waiting until `finishSignIn` or `sign-in-cancel`, as a real browser sign-in does. */
  holdSignIn?: boolean;
  /** What run --item prints for a run instead of its fixture detail. */
  runDetail?: (card: Card) => unknown;
  /** The hill climbs the host starts with, instead of the four of fixtures.experimentCards(). */
  experiments?: ExperimentCard[];
  /** What sessions prints instead of fixtures.sessions(), read at each call. */
  sessions?: () => SessionList;
  /** What experiment-status prints for a hill climb instead of its fixture detail. */
  experimentDetail?: (card: ExperimentCard) => unknown;
  /** What experiment-results prints for a finished hill climb instead of its fixture result. */
  experimentResults?: (card: ExperimentCard) => unknown;
  /** The agent saves each hill climb's plan before the page's first plan write, so that write is
   * refused with exit 10 as the plan revision's compare-and-swap refuses it. */
  planMovedOn?: boolean;
  /** The chats the host starts with, instead of the three of fixtures.chatCards(). */
  chats?: ChatCard[];
  /** Why Golem's server refuses to rerun or continue a run, by run ID, once confirmed. */
  serverRefuses?: Record<string, string>;
  /** Another window changes each run's review before the page's first review action, so that
   * action is refused with exit 10 as the run store's compare-and-swap refuses it. */
  reviewMovedOn?: boolean;
  /** Promotion writes the first file and fails the others, as a write failure partway does. */
  partialPromotion?: boolean;
  /** What a call of action with args waits for before it runs, as a slow command keeps the page
   * waiting, or why it fails when the promise rejects; undefined runs it at once. */
  wait?: (action: string, args: string[]) => Promise<void> | undefined;
}

/** Prompting Time passes a page at most 8 MiB of what an action prints, and none of it when the
 * action printed more. */
const OUTPUT_BYTES = 8 * 1024 * 1024;

function printedBytes(json: unknown): number {
  return new TextEncoder().encode(typeof json === "string" ? json : JSON.stringify(json)).length;
}

/** The actions prompting-time-plugin.json declares, and which of them need a confirmation. */
const DECLARED = new Set([
  "status",
  "runs",
  "run",
  "delete",
  "rerun",
  "continue",
  "create-run",
  "catalog",
  "trends",
  "sessions",
  "session-estimates",
  "providers",
  "check-providers",
  "sign-in",
  "sign-in-code",
  "sign-in-cancel",
  "stage-key",
  "set-key",
  "score",
  "backfill",
  "monitor",
  "insights",
  "tools",
  "get-settings",
  "save-settings",
  "cancel",
  "select-candidate",
  "save-draft",
  "reset-draft",
  "promote",
  "dismiss",
  "experiments",
  "experiment-new",
  "experiment-plan",
  "experiment-start",
  "experiment-status",
  "experiment-results",
  "experiment-view-add",
  "experiment-view-remove",
  "experiment-cancel",
  "experiment-resume",
  "skill-install",
  "chats",
  "chat-new",
  "chat-read",
  "chat-send",
  "chat-approve",
  "chat-cancel",
  "chat-delete",
  "chat-queue-edit",
  "chat-queue-remove",
  "chat-queue-resume",
  "chat-steer",
]);
const CONFIRM = new Set([
  "delete",
  "rerun",
  "continue",
  "create-run",
  "sign-in",
  "score",
  "backfill",
  "monitor",
  "promote",
  "experiment-start",
  "experiment-resume",
  "skill-install",
  "chat-delete",
]);
const REVIEW_ACTIONS = new Set(["select-candidate", "save-draft", "reset-draft", "promote", "dismiss"]);

/** A refusal at a confirm action's --print, as Prompting Time reports it: Golem printed reason
 * on stderr and exited 1, and the confirmation showed it. */
function refusal(reason: string): CallError {
  return new CallError(reason, { stage: "preview", exit_code: 1, stderr: `${reason}\n` });
}

export function createFakeHost(send: (message: HostMessage) => void, options: FakeHostOptions = {}) {
  let runs: Card[] = options.runs ?? fixtures.cards();
  let settings: Record<string, unknown> = fixtures.settings();
  let providers: ProviderCheck = { format: 1, checked_at: null, providers: [] };
  let signIn: SignIn | null = null;
  let finishSignIn: ((state: SignIn["state"]) => void) | null = null;
  /** The key stage-key holds for set-key, by provider, as <state>/staged-<provider>-key holds it. */
  const staged = new Map<string, string>();
  const tools: Record<string, ToolRun> = {};
  /** Every message the page sent that fits the protocol, in order. */
  const received: PageMessage[] = [];
  /** Codes the page typed into a waiting sign-in, and the setups New run started. */
  const codes: string[] = [];
  const setups: unknown[] = [];
  /** Each run's review after the page changed it, with its revision, by run ID. */
  const reviews = new Map<string, { review: Record<string, unknown>; revision: number }>();
  let experiments: ExperimentCard[] = options.experiments ?? fixtures.experimentCards();
  /** Each hill climb's plan after the page saved one, with its revision, by experiment ID. */
  const plans = new Map<string, { plan: Record<string, unknown>; revision: number }>();
  let chats: ChatCard[] = options.chats ?? fixtures.chatCards();
  /** Each chat's items after the page or the agent added one, by chat ID. */
  const chatItems = new Map<string, ChatItem[]>();
  const post = (update: HostUpdate) => send({ ...update, version: PROTOCOL_VERSION });
  const changed = (file: string) => queueMicrotask(() => post({ type: "changed", files: [file] }));

  function flag(args: string[], name: string): string {
    const at = args.indexOf(name);
    if (at < 0 || !args[at + 1]) throw new Error(`${name} is required`);
    return args[at + 1];
  }
  const item = (args: string[]) => flag(args, "--item");
  /** Every --item, as delete, rerun, and continue take them for the runs checked in the list. */
  const items = (args: string[]) => args.flatMap((arg, at) => (arg === "--item" && args[at + 1] ? [args[at + 1]] : []));

  /** Runs `act` on each run as Golem does for several --item: going on past a run the server
   * refuses, printing each one's result or error, and failing when every run was refused. */
  function each(ids: string[], act: (id: string) => unknown): unknown {
    const results = ids.map((id) => {
      const reason = options.serverRefuses?.[id];
      return reason ? { item: id, error: reason } : { item: id, result: act(id) };
    });
    if (results.every((result) => "error" in result)) {
      const reason = results.map((result) => `${result.item}: ${(result as { error: string }).error}`).join("; ");
      throw new CallError(reason, { stage: "run", exit_code: 1, stderr: `${reason}\n` });
    }
    return ids.length === 1 && "result" in results[0] ? results[0].result : { format: 1, results };
  }

  function startRun(): { format: 1; run_id: string; status: string; route: string } {
    const run_id = `run-new${runs.length}`;
    const base = runs[0];
    runs = [{ ...base, run_id, status: "scoring", label: "Scoring", dot: "running", group: "running", proposal: null, deletable: false }, ...runs];
    return { format: 1, run_id, status: "scoring", route: `/runs/${run_id}` };
  }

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
  /** Saves the chat's items and status, as the action and then the daemon write them, and reports the
   * change as Golem's runs-changed file does. */
  function moveChat(card: ChatCard, items: ChatItem[], status: ChatCard["status"], title = card.title) {
    chatItems.set(card.chat_id, items);
    chats = chats.map((chat) => (chat.chat_id === card.chat_id ? { ...chat, status, title } : chat));
    changed("runs-changed");
    return { format: 1, chat_id: card.chat_id, status };
  }

  function recordTool(tool: string, args: Record<string, unknown>, output: string): ToolRun & { tool: string } {
    const run: ToolRun = { state: "done", args, started_at: "2026-11-26T18:00:00+00:00", finished_at: "2026-11-26T18:01:00+00:00", exit_code: 0, output };
    tools[tool] = run;
    return { tool, ...run };
  }

  /** A review action as crates/golem/src/review.rs runs it: refused with exit 10
   * when --revision isn't the review's revision, else one change and the next revision. */
  function decide(action: string, args: string[]): unknown {
    const id = item(args);
    const found = runs.find((card) => card.run_id === id);
    if (!found) throw new Error(`There is no run ${id}.`);
    const shown = fixtures.detail(found);
    const current = reviews.get(id) ?? { review: shown.reflection_review as Record<string, unknown>, revision: shown.reflection_review_revision };
    if (Number(flag(args, "--revision")) !== current.revision) {
      const reason = "Reflection review revision is stale. Read the run again and retry.";
      throw new CallError(reason, { stage: action === "promote" ? "preview" : "run", exit_code: 10, stderr: `${reason}\n` });
    }
    let review = current.review;
    if (action === "select-candidate") review = { ...review, selected_candidate_id: flag(args, "--candidate"), draft: null };
    else if (action === "save-draft") {
      const contents = JSON.parse(args[args.length - 1]) as Record<string, string | null>;
      const result = shown.reflecting_result as { baseline: { targets: { locator: string }[] } };
      const targets = result.baseline.targets.map((target) => ({ ...target, content: contents[target.locator] ?? null, exists: contents[target.locator] != null }));
      review = { ...review, draft: { candidate_id: review.selected_candidate_id, revision: `draft-${current.revision}`, bundle: { revision: `draft-${current.revision}`, scope: null, targets } } };
    } else if (action === "reset-draft") review = { ...review, draft: null };
    else if (action === "dismiss") review = { ...review, status: "dismissed" };
    else {
      const outcomes = [
        { locator: "outcome/CLAUDE.md", action: "update", status: "applied", reason: null, message: null },
        ...(options.partialPromotion ? [{ locator: "outcome/AGENTS.md", action: "update", status: "not_applied", reason: "write_failed", message: "disk full" }] : []),
      ];
      review = { ...review, status: options.partialPromotion ? "partial" : "promoted", receipt: { outcomes } };
    }
    reviews.set(id, { review, revision: current.revision + 1 });
    changed("runs-changed");
    return { format: 1, run_id: id, revision: current.revision + 1, review };
  }

  async function run(action: string, args: string[]): Promise<unknown> {
    if (options.reviewMovedOn && REVIEW_ACTIONS.has(action) && !reviews.has(item(args))) {
      const shown = fixtures.detail(runs.find((card) => card.run_id === item(args))!);
      reviews.set(item(args), { review: shown.reflection_review as Record<string, unknown>, revision: shown.reflection_review_revision + 1 });
    }
    if (options.planMovedOn && action === "experiment-plan" && args.includes("--revision") && !plans.has(item(args))) {
      const card = experimentOf(item(args));
      plans.set(card.experiment_id, { plan: fixtures.experimentPlan(card), revision: 2 });
    }
    if (!DECLARED.has(action)) throw new Error(`Golem declares no ${action} action.`);
    // Only a held call waits, so the others keep their timing.
    const waiting = options.wait?.(action, args);
    if (waiting) await waiting;
    if (CONFIRM.has(action)) {
      if (args.some((arg) => arg === "--print" || arg === "--expect")) {
        throw new Error(`${action} asks to confirm first, so Prompting Time adds --print and --expect itself.`);
      }
      if (action === "delete" || action === "continue") {
        for (const id of items(args)) {
          const found = runs.find((card) => card.run_id === id);
          if (!found) throw refusal(`There is no run ${id}.`);
          if (action === "delete" && !found.deletable) throw refusal(`${found.run_id} is ${found.status}; cancel it in Golem before deleting it.`);
          if (action === "continue" && !found.next_stage) throw refusal(`${found.run_id} is ${found.label}, so it isn't waiting for Continue.`);
        }
      }
      // What the hill-climb actions refuse at --print, before Prompting Time asks.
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
      if (!(await options.confirm?.(action, args))) throw new CallError("Nothing ran: the confirmation was cancelled.", { stage: "cancelled" });
    }
    switch (action) {
      case "runs": {
        // As crates/golem/src/cards.rs lists them: newest first, every run from --since on and
        // each older one that isn't done.
        const since = args.includes("--since") ? Date.parse(flag(args, "--since")) : null;
        const newest = [...runs].sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
        return {
          format: 1,
          since: since === null ? null : new Date(since).toISOString(),
          runs: newest.filter((card) => since === null || Date.parse(card.created_at) >= since || card.group !== "done"),
          last_run_at: newest.find((card) => card.status !== "created")?.created_at ?? null,
        };
      }
      case "run": {
        const id = item(args);
        const found = runs.find((card) => card.run_id === id);
        if (!found) throw new Error(`There is no run ${id}.`);
        const shown = options.runDetail ? options.runDetail(found) : fixtures.detail(found);
        const changedReview = reviews.get(id);
        return { format: 1, run: changedReview ? { ...(shown as object), reflection_review: changedReview.review, reflection_review_revision: changedReview.revision } : shown };
      }
      case "cancel":
        return each(items(args), (id) => {
          runs = runs.map((card) => (card.run_id === id ? { ...card, status: "cancelled", label: "Cancelled", dot: "idle", group: "done", next_stage: null, deletable: true } : card));
          changed("runs-changed");
          return { format: 1, run_id: id, status: "cancelled" };
        });
      case "select-candidate":
      case "save-draft":
      case "reset-draft":
      case "promote":
      case "dismiss":
        return decide(action, args);
      case "delete": {
        const ids = items(args);
        runs = runs.filter((card) => !ids.includes(card.run_id));
        changed("runs-changed");
        return `Deleted ${ids.join(", ")}.`;
      }
      case "rerun":
        return each(items(args), () => startRun());
      case "continue":
        return each(items(args), (id) => {
          runs = runs.map((card) =>
            card.run_id === id ? { ...card, status: "judging", label: "Judging", dot: "running", group: "running", progress: null, next_stage: null } : card,
          );
          changed("runs-changed");
          return { format: 1, run_id: id, status: "judging", route: `/runs/${id}` };
        });
      case "create-run":
        setups.push(JSON.parse(args[0]));
        return startRun();
      case "catalog":
        return fixtures.catalog();
      case "trends":
        return fixtures.analysis();
      case "sessions":
        return options.sessions ? options.sessions() : fixtures.sessions();
      case "session-estimates": {
        const all = fixtures.sessionEstimates();
        return Object.fromEntries(args.filter((id) => id in all).map((id) => [id, all[id]]));
      }
      case "providers":
        return { ...providers, sign_in: signIn };
      case "check-providers":
        providers = fixtures.providerCheck();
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
      case "stage-key":
        staged.set(item(args), flag(args, "--key"));
        return { format: 1, staged: item(args) };
      case "set-key": {
        const provider = item(args);
        if (args.includes("--key")) throw new Error("set-key takes no --key; stage-key holds the key.");
        const key = staged.get(provider);
        staged.delete(provider);
        if (!key) throw new Error("No key given; nothing saved.");
        if (key === "bad-key") throw new Error("https://api.openai.com/v1/models refused the key (HTTP 401); nothing saved.");
        providers = fixtures.providerCheck();
        providers.providers = providers.providers.map((p) => (p.id === provider ? { ...p, state: "signed_in", detail: null } : p));
        return { format: 1, saved: "Saved in Golem's state folder.", providers };
      }
      case "score":
        return recordTool("score", { hours: Number(flag(args, "--hours")) }, "Scored 3 turns, 1 sessions, 0 subagents (12 scores). Wrote 12.");
      case "backfill":
        return recordTool("backfill", { start: flag(args, "--start"), end: args.includes("--end") ? flag(args, "--end") : null }, "Backfilled 40 scores.");
      case "monitor":
        return recordTool("monitor", {}, "No new significant regressions (0 already alerted, 2 tentative/low-confidence).");
      case "insights": {
        const kind = flag(args, "--kind");
        const run = recordTool("insights", { kind }, `Table for ${kind}`);
        // Judge agreement has a table; the others show their text.
        if (kind === "judges") {
          run.tables = tools.insights.tables = [
            { title: "Judge agreement", columns: ["Judge", "Reference", "Sessions"], rows: [["session_outcome_quality", "outcome.tests_passed", "6"]] },
          ];
        }
        return run;
      }
      case "tools":
        return { format: 1, tools };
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
      case "skill-install": {
        const name = flag(args, "--name");
        const dir = `/Users/me/.claude/skills/${name}`;
        const backup = `/Users/me/.claude/skill-backups/2026-12-04-before-${flag(args, "--label")}/${name}`;
        return { format: 1, experiment_id: item(args), arm: flag(args, "--arm"), skill: `${dir}/SKILL.md`, backup, undo: `rm -rf '${dir}' && cp -R '${backup}' '${dir}'` };
      }
      case "chats":
        return { format: 1, chats };
      case "chat-new": {
        const chat_id = `chat-new${chats.length}`;
        chats = [{ chat_id, created_at: "2026-12-04T20:00:00+00:00", harness: "devin", status: "idle", title: "", experiments: [] }, ...chats];
        chatItems.set(chat_id, []);
        changed("runs-changed");
        return { format: 1, chat_id };
      }
      case "chat-read": {
        const card = chatOf(item(args));
        return fixtures.chatDetail(card, itemsOf(card));
      }
      case "chat-send": {
        // As the action does: the user's message is saved and the chat waits for the daemon.
        const card = chatOf(item(args));
        const text = args[args.length - 1];
        const items = itemsOf(card);
        const seq = (items.at(-1)?.seq ?? 0) + 1;
        // While the agent works the action queues the message instead.
        if (card.status !== "idle") return moveChat(card, [...items, { seq, at: "2026-12-04T20:01:00+00:00", kind: "queued", status: "queued", queue_id: `q-${seq}`, text }], card.status);
        return moveChat(card, [...items, { seq, at: "2026-12-04T20:01:00+00:00", kind: "user", text }], "waiting", card.title || text);
      }
      case "chat-approve": {
        const card = chatOf(item(args));
        const request = flag(args, "--request");
        const option = flag(args, "--option");
        const items = itemsOf(card);
        // Permission requests, questions, and plans are all answered with one of their options.
        const asked = items.find((entry) => (entry.kind === "permission" || entry.kind === "question" || entry.kind === "plan") && entry.request_id === request);
        if (!asked || !(asked.kind === "permission" || asked.kind === "question" || asked.kind === "plan") || asked.status !== "waiting" || card.status !== "needs_you")
          throw new CallError(`Chat ${card.chat_id} has no unanswered request ${request}.`, { stage: "run", exit_code: 1, stderr: `Chat ${card.chat_id} has no unanswered request ${request}.\n` });
        if (!asked.options.some((offered) => offered.option_id === option))
          throw new CallError(`Request ${request} offers no option ${option}.`, { stage: "run", exit_code: 1, stderr: `Request ${request} offers no option ${option}.\n` });
        return moveChat(
          card,
          items.map((entry) => (entry === asked ? { ...asked, status: "answered" as const, answer: option } : entry)),
          "running",
        );
      }
      case "chat-cancel": {
        const card = chatOf(item(args));
        return moveChat(card, itemsOf(card), "idle");
      }
      case "chat-delete": {
        // As the action does: the chat goes, and its hill climbs stay, no longer linked to it.
        const card = chatOf(item(args));
        chats = chats.filter((chat) => chat !== card);
        chatItems.delete(card.chat_id);
        changed("runs-changed");
        return `Deleted ${card.chat_id}.`;
      }
      case "chat-queue-remove":
      case "chat-queue-edit":
      case "chat-steer": {
        // A queued message leaves the queue: removed, or (for steer) sent as the next turn.
        const card = chatOf(item(args));
        const queue = flag(args, "--queue");
        const items = itemsOf(card);
        const queued = items.find((entry) => entry.kind === "queued" && entry.queue_id === queue);
        if (!queued || queued.kind !== "queued")
          throw new CallError(`Chat ${card.chat_id} has no queued message ${queue}; it was sent or removed.`, { stage: "run", exit_code: 1, stderr: "" });
        if (action === "chat-queue-edit") return moveChat(card, items.map((entry) => (entry === queued ? { ...queued, text: args.at(-1)! } : entry)), card.status);
        const rest = items.filter((entry) => entry !== queued);
        if (action === "chat-queue-remove") return moveChat(card, rest, card.status);
        const seq = Math.max(...rest.map((entry) => entry.seq)) + 1;
        return moveChat(card, [...rest, { seq, at: queued.at, kind: "user", text: queued.text }], "waiting");
      }
      case "get-settings":
        return settings;
      case "save-settings": {
        // Two of the checks crates/golem/src/settings.rs makes, refused as it does.
        const changes = JSON.parse(args[0]) as Record<string, unknown>;
        const refuse = (reason: string) => new CallError(reason, { stage: "run", exit_code: 2, stderr: `Configuration error: ${reason}\n` });
        if ("port" in changes && !(Number.isInteger(changes.port) && (changes.port as number) >= 1 && (changes.port as number) <= 65535))
          throw refuse("port must be a whole number from 1 to 65535");
        if (typeof changes.alert_webhook === "string" && changes.alert_webhook && !changes.alert_webhook.startsWith("https://"))
          throw refuse("alert_webhook must be blank or an https:// URL");
        const ces = { ...(settings.ces as object), ...(changes.ces as object | undefined) };
        const models = { ...(settings.models as object), ...(changes.models as object | undefined) };
        settings = { ...settings, ...changes, ces, models };
        changed("settings.json");
        return settings;
      }
      default:
        throw new Error(`The fake host does not run ${action}.`);
    }
  }

  return {
    received,
    codes,
    setups,
    /** Runs what the page sent, dropping a message that does not fit protocol 2. */
    receive(data: unknown) {
      const message = readPageMessage(data);
      if (!message) return;
      received.push(message);
      if (message.type === "ready") {
        if (options.openOnReady) post({ type: "open", route: options.openOnReady });
        return;
      }
      run(message.action, message.args).then(
        (json) =>
          printedBytes(json) <= OUTPUT_BYTES
            ? post({ type: "result", reply_to: message.id, json })
            : post({
                type: "error",
                reply_to: message.id,
                message: `${message.action}'s output was larger than 8 MiB, the most Prompting Time passes to a page, so none of it was sent.`,
                stage: "run",
                truncated: true,
              }),
        (error) =>
          post({
            type: "error",
            reply_to: message.id,
            message: error instanceof Error ? error.message : String(error),
            ...(error instanceof CallError ? error.failure : {}),
          }),
      );
    },
    open: (route: string) => post({ type: "open", route }),
    changed: (files: string[] | null) => post({ type: "changed", files }),
    /** Saves a hill climb's plan at its next revision, as the chat's agent does with experiment-plan. */
    agentSavesPlan: (experimentId: string, plan: Record<string, unknown>) => {
      const card = experimentOf(experimentId);
      plans.set(experimentId, { plan, revision: planOf(card).revision + 1 });
      changed("runs-changed");
    },
    /** Saves a draft of a run's review at its current revision, as another window does. */
    anotherWindowSavesDraft: (runId: string, contents: Record<string, string | null>) => {
      const found = runs.find((card) => card.run_id === runId)!;
      const revision = reviews.get(runId)?.revision ?? fixtures.detail(found).reflection_review_revision;
      decide("save-draft", ["--item", runId, "--revision", String(revision), JSON.stringify(contents)]);
    },
    /** Ends a held sign-in as the browser sign-in finishing would. */
    finishSignIn: () => finishSignIn?.("signed_in"),
    /** The calls the page made, as action and arguments. */
    calls: () => received.flatMap((message) => (message.type === "call" ? [[message.action, ...message.args]] : [])),
  };
}
