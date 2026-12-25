// Words and plan reading the Hill climbs pages share.
import { signed } from "../format";
import type { ExperimentCard, ExperimentStatus } from "../shared/types";
import { clearsWords } from "./charts/common";
import type { ChatStatus } from "./chatTypes";
import { bestArm } from "./vizTypes";

/** A chat's status in words. Only "Needs you" (orange) and "Failed" (red) take a color. */
export const CHAT_STATUS_WORDS: Record<ChatStatus, string> = {
  waiting: "Waiting for the agent",
  running: "Agent working",
  needs_you: "Needs you",
  idle: "Your turn",
  stopping: "Stopping",
};

/** The AIs the chat's picker and history name, as Ditto's pickers name them. */
export const AIS = [
  { id: "claude", label: "Claude Code" },
  { id: "codex", label: "Codex" },
  { id: "devin", label: "Devin" },
] as const;

/** A chat's agent in words: an AI by AIS's name, "cursor" Cursor, and a custom command "Custom agent". */
export const harnessName = (harness: string) =>
  AIS.find((ai) => ai.id === harness)?.label ?? (harness === "custom" ? "Custom agent" : harness ? harness[0].toUpperCase() + harness.slice(1) : "Agent");

export const STATUS_WORDS: Record<ExperimentStatus, string> = {
  draft: "Draft",
  pilot: "Pilot running",
  running: "Running",
  done: "Done",
  failed: "Failed",
  cancelled: "Cancelled",
};

/** A card's verdict in a few words at its best arm, such as "labeled +0.22 · beats base", or what
 * it has instead: no comparison when it finished without one, else no result yet. */
export function verdictWords(card: ExperimentCard): string {
  const best = bestArm(card);
  if (best) return `${best.arm} ${signed(best.delta)} · ${clearsWords(best.clears, best.base).words}`;
  return card.status === "done" ? "No comparison" : "No result yet";
}

/** "hidden_answers" → "hidden answers". */
export const safeguardWords = (safeguard: string) => safeguard.replace(/_/g, " ");

export interface PlanArm {
  id: string;
  skill_dir: string | null;
}

export interface PlanStep {
  name: string;
  type: string;
  provider: string;
  model: string;
  tools: boolean;
  judges: number | null;
  metrics: string[];
}

/** The plan fields the page shows. */
export interface PlanFacts {
  question: string;
  dataset: string;
  split: string;
  /** The first arm is the base every other arm is compared with. */
  arms: PlanArm[];
  steps: PlanStep[];
  primary_metric: string;
  pilot_items: number | null;
  /** The steps a study compares, such as judges, when the plan compares steps instead of arms; empty when Golem picks them. */
  compared_steps: string[] | null;
}

const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const text = (value: unknown) => (typeof value === "string" ? value : "");
const records = (value: unknown) => (Array.isArray(value) ? value.filter(isRecord) : []);

/** A study's compared steps as the plan's `compare.subjects` lists them (empty when it lists none and
 * Golem picks them), or null when the plan compares arms. */
function comparedSteps(plan: Record<string, unknown>): string[] | null {
  const compare = isRecord(plan.compare) ? plan.compare : null;
  if (compare?.subject !== "steps") return null;
  return Array.isArray(compare.subjects) ? compare.subjects.filter((name): name is string => typeof name === "string") : [];
}

/** The plan as saved. A draft's plan may be any JSON object the agent saved, problems and all, so
 * each field the page shows is read on its own, and one missing or of the wrong kind reads empty. */
export function readPlan(plan: Record<string, unknown>): PlanFacts {
  return {
    question: text(plan.question),
    dataset: text(plan.dataset),
    split: text(plan.split),
    arms: records(plan.arms).map((arm) => ({ id: text(arm.id), skill_dir: text(arm.skill_dir) || null })),
    steps: records(plan.steps).map((step) => ({
      name: text(step.name),
      type: text(step.type),
      provider: text(step.provider),
      model: text(step.model),
      tools: step.tools === true,
      judges: typeof step.judges === "number" ? step.judges : null,
      metrics: Array.isArray(step.metrics) ? step.metrics.filter((metric): metric is string => typeof metric === "string") : [],
    })),
    primary_metric: text(plan.primary_metric),
    pilot_items: typeof plan.pilot_items === "number" ? plan.pilot_items : null,
    compared_steps: comparedSteps(plan),
  };
}

/** The last folder of a path: "/x/skills/matt-voice" → "matt-voice". */
export const folderName = (path: string) => path.split("/").filter(Boolean).at(-1) ?? "";
