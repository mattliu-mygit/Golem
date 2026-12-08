// Words and plan reading the Hill climbs pages share.
import type { ExperimentStatus } from "../shared/types";

/** The one line both pages show where prototype F had its chat, until the page hosts the agent. */
export const AGENT_NOTE =
  "An agent in Devin or Claude Code drives hill climbs with the hill-climb skill; this page shows each plan, its progress, and its result.";

export const STATUS_WORDS: Record<ExperimentStatus, string> = {
  draft: "Draft",
  pilot: "Pilot running",
  running: "Running",
  done: "Done",
  failed: "Failed",
  cancelled: "Cancelled",
};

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
}

const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value);
const text = (value: unknown) => (typeof value === "string" ? value : "");
const records = (value: unknown) => (Array.isArray(value) ? value.filter(isRecord) : []);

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
  };
}

/** The last folder of a path: "/x/skills/matt-voice" → "matt-voice". */
export const folderName = (path: string) => path.split("/").filter(Boolean).at(-1) ?? "";
