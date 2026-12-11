import { validateView, type View } from "solid-ditto/viz";
import type { Experiment, ExperimentResults } from "../shared/types";

// Prototype only (layout C): one finished hill climb as Ditto's `experiment` view, which draws
// compact in a chat message with its question, what it compared, its verdict, and its charts.

const ARM_WORDS = { up: { tone: "good", words: "beats base" }, down: { tone: "bad", words: "worse than base" }, none: { tone: "neutral", words: "within noise" } } as const;

/**
 * The hill climb's result as an `experiment` view: a step study shows Golem's ranking; an arm
 * comparison draws each arm's difference from the base with its 95% range. Null when it has no result yet or Ditto refuses what this builds.
 */
export function climbView(detail: Experiment, results: ExperimentResults | null): View | null {
  if (!results) return null;
  const golem = (results.views ?? []).filter((entry) => entry.source === "golem").map((entry) => entry.view);
  let data: Record<string, unknown> | null = null;
  if (results.compare?.subject === "steps") {
    const ranking = golem.find((view) => view.kind === "ranking" && view.ditto_view === 2);
    if (!ranking) return null;
    data = {
      question: detail.question || "Untitled hill climb",
      compared: `${results.compare.subjects.length} steps, by ${results.primary_metric}`,
      verdict: String(ranking.summary),
      // Only the ranking: the card stays short in the chat, and Open shows the other views.
      leaderboard: ranking,
    };
  } else if (results.comparison) {
    const comparison = results.comparison;
    data = {
      question: detail.question || "Untitled hill climb",
      compared: `${comparison.arms.length === 1 ? "1 arm" : `${comparison.arms.length} arms`} against ${comparison.base}, by ${comparison.metric}`,
      verdict: comparison.verdict.split("\n")[0],
      views: [
        {
          kind: "intervals",
          title: `Each arm against ${comparison.base}`,
          summary: comparison.verdict.split("\n").join("; "),
          metric: { label: `${comparison.metric} difference`, unit: "points" },
          data: {
            reference: { value: 0, label: `same as ${comparison.base}` },
            rows: comparison.arms.map((arm) => ({ id: arm.arm, label: arm.arm, value: arm.delta, lo: arm.lo, hi: arm.hi, ...ARM_WORDS[arm.clears] })),
          },
        },
      ],
    };
  }
  if (!data) return null;
  const view = { ditto_view: 2, kind: "experiment", title: detail.question || "Untitled hill climb", summary: String(data.verdict), data };
  const checked = validateView(view);
  return checked.ok ? checked.view : null;
}
