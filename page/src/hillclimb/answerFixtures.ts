// Dev fixtures: two judge studies as experiment-results serves them, with the chat whose agent ran
// each. Golem built them from invented scores through its real ranking and answer
// (crates/golem/src/experiments/answers.rs writes answer-studies.gen.json), so the page draws the
// real format. The dev host adds them; the page's tests read them too.
import * as fixtures from "../fixtures";
import type { ExperimentCallList, ExperimentCard, ExperimentView } from "../shared/types";
import generated from "./answer-studies.gen.json";
import type { ChatItem } from "solid-ditto/chat";
import type { ChatCard } from "./chatTypes";
import type { VizResults } from "./vizTypes";

/** The parts of experiment-results the generated file keeps. */
interface Served {
  plan: Record<string, unknown>;
  question: string;
  calls: VizResults["calls"];
  calls_detail: unknown[];
  compare: unknown;
  leaderboard: { rows: { label: string }[] };
  views: unknown[];
  step_scores: unknown;
}

const studies = generated as unknown as Record<"tie" | "clear", Served>;

/** Each study's experiment, the chat that ran it, and when. */
export const ANSWER_STUDIES: Record<string, { served: Served; chat: string; created: string }> = {
  "exp-judges04": { served: studies.tie, chat: "chat-judges4", created: "2026-12-04T21:00:00+00:00" },
  "exp-judges05": { served: studies.clear, chat: "chat-judges5", created: "2026-12-04T22:00:00+00:00" },
};

export function answerStudyCards(): ExperimentCard[] {
  return Object.entries(ANSWER_STUDIES).map(([id, study]) => ({ experiment_id: id, status: "done", created_at: study.created, question: study.served.question, split: "tune", verdict: null }));
}

export function answerStudyDetail(card: ExperimentCard) {
  const { served } = ANSWER_STUDIES[card.experiment_id];
  return fixtures.experiment(card, served.plan);
}

/** What experiment-calls prints for the study. */
export function answerStudyCalls(card: ExperimentCard): ExperimentCallList {
  return { format: 1, experiment_id: card.experiment_id, calls: ANSWER_STUDIES[card.experiment_id].served.calls_detail as ExperimentCallList["calls"] };
}

/** What experiment-results prints for the study. */
export function answerStudyResults(card: ExperimentCard): VizResults {
  const { served } = ANSWER_STUDIES[card.experiment_id];
  return {
    ...fixtures.experimentResults(card),
    primary_metric: "closeness",
    comparison: null,
    accepted: [],
    disagreements: [],
    item_scores: [],
    calls: served.calls,
    ran_without: [],
    compare: served.compare as VizResults["compare"],
    leaderboard: served.leaderboard as VizResults["leaderboard"],
    views: served.views as ExperimentView[],
    step_scores: served.step_scores as VizResults["step_scores"],
    install_relevant: false,
  };
}

export function answerStudyChats(): ChatCard[] {
  return Object.entries(ANSWER_STUDIES).map(([id, study]) => ({ chat_id: study.chat, created_at: study.created, harness: "devin", status: "idle", title: study.served.question, experiments: [id] }));
}

export function answerStudyChatItems(card: ChatCard): ChatItem[] {
  const id = card.experiments[0];
  const { served } = ANSWER_STUDIES[id];
  const at = (time: string) => Date.parse(`${ANSWER_STUDIES[id].created.slice(0, 10)}T${time}+00:00`);
  const names = served.leaderboard.rows.map((row) => row.label).join(", ");
  return [
    { kind: "user", id: "u1", text: `${card.title} Use 40 of my review comments.`, at: at("21:00:00") },
    {
      kind: "assistant",
      id: "a1",
      text: `I'll have ${names} score each comment's five drafts (verbatim, paraphrase, partial, plausible, off-topic) for closeness to your real comment, and rank them by how many rung pairs each scores in your order.`,
      streaming: false,
    },
    { kind: "step", id: "s1", tool: "other", title: "mcp__golem__experiment_new", detail: null, status: "completed", started_at: at("21:01:00") },
    { kind: "assistant", id: "a2", text: "Done. The result is on the right.", streaming: false },
    { kind: "ended", id: "e1", reason: "completed", error: null },
  ];
}
