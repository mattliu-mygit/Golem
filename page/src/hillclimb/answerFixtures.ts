// Dev fixtures: two judge studies as experiment-results serves them, with the chat whose agent ran
// each. Golem built them from invented scores through its real ranking and answer
// (crates/golem/src/experiments/answers.rs writes answer-studies.gen.json), so the page draws the
// real format. The dev host adds them; the page's tests read them too.
import * as fixtures from "../fixtures";
import type { ExperimentCard, ExperimentView } from "../shared/types";
import generated from "./answer-studies.gen.json";
import type { ChatCard, ChatItem } from "./chatTypes";
import type { VizCall, VizResults } from "./vizTypes";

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
    calls_detail: served.calls_detail as VizCall[],
    timeline: undefined,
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
  const at = (time: string) => `${ANSWER_STUDIES[id].created.slice(0, 10)}T${time}+00:00`;
  const names = served.leaderboard.rows.map((row) => row.label).join(", ");
  return [
    { seq: 1, at: at("21:00:00"), kind: "user", text: `${card.title} Use 40 of my review comments.` },
    { seq: 2, at: at("21:00:40"), kind: "agent", text: `I'll have ${names} score each comment's five drafts (verbatim, paraphrase, partial, plausible, off-topic) for closeness to your real comment, and rank them by how many rung pairs each scores in your order.` },
    { seq: 3, at: at("21:01:00"), kind: "tool", tool_call_id: "call-1", title: `bin/golem experiment-start --item ${id}`, tool_kind: "execute", status: "completed" },
    { seq: 4, at: at("21:40:00"), kind: "agent", text: "Done. The result is on the right." },
  ];
}
