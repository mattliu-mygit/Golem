import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { AGENT_GUIDE, validateView } from "solid-ditto/viz";
import { describe, expect, it } from "vitest";
import * as fixtures from "../fixtures";
import type { ExperimentCard } from "../shared/types";
import { renderWithFakeHost } from "../test/connect";
import builtViews from "./golem-views.gen.json";

const click = (element: Element) => (dom.click(element), flush());
const key = (element: Element, name: string) => (dom.keyDown(element, { key: name }), flush());

const judgeStudy = fixtures.judgeStudyCard();
const withJudgeStudy = {
  experiments: [judgeStudy, ...fixtures.experimentCards()],
  experimentResults: (card: ExperimentCard) => (card.experiment_id === judgeStudy.experiment_id ? fixtures.judgeStudyResults(card) : fixtures.experimentResults(card)),
};

const VIEW_BLOCK = [
  "Here is the ranking:",
  "",
  "```ditto-view",
  JSON.stringify({
    ditto_view: 1,
    kind: "ranking",
    title: "Judges by pairs in order",
    summary: "m (j_a) orders the most pairs right.",
    metric: { label: "pairs in order", better: "higher" },
    data: { rows: [{ id: "j_a", label: "m (j_a)", value: 0.93 }, { id: "panel", label: "panel", value: 0 }] },
  }),
  "```",
].join("\n");

describe("a step comparison's result", () => {
  it("answers with Golem's leaderboard views, lists the agent's view, and has no arms verdict or Install", async () => {
    renderWithFakeHost({ ...withJudgeStudy, openOnReady: "/hillclimbs/exp-judges01" });
    const result = await screen.findByRole("region", { name: "Result" });
    const figures = [...result.querySelectorAll(".dt-title")].map((title) => title.textContent);
    expect(figures).toEqual(["Steps by rung pairs ordered right", "Each step's mean closeness per rung of the known order", "Ties per judge"]);
    expect(result).toHaveTextContent("m (j_a) ranks first at 0.93");
    expect(within(result).getByRole("region", { name: "Added by the agent" })).toHaveTextContent("Ties per judge");
    expect(result.querySelector(".m-hc-verdict")).toBeNull();
    expect(within(result).queryByRole("list", { name: "Each arm against base" })).not.toBeInTheDocument();
    expect(within(result).queryByRole("heading", { name: "Install" })).not.toBeInTheDocument();
    expect(result).not.toHaveTextContent("nothing to install");
    expect(result).not.toHaveTextContent("Can't draw this chart");
  });

  it("holds views Ditto accepts", () => {
    for (const entry of fixtures.judgeStudyResults(judgeStudy).views ?? []) expect(validateView(entry.view)).toMatchObject({ ok: true });
  });

  it("gets views from Golem that Ditto accepts", () => {
    // What crates/golem/src/experiments/views.rs builds for its step-study test; Golem checks
    // only a view's envelope, so this is where each kind's data meets Ditto's validator.
    // The last two are bump charts an agent saved with metrics before Golem refused them there,
    // as Golem serves them: drawable, unless the data itself is wrong.
    expect(builtViews.map((entry) => entry.id)).toEqual(["golem-ranking", "golem-ladder", "golem-dist", "golem-agreement", "golem-cost", "view-saved-bump", "view-saved-bump-short"]);
    const expected: Record<string, { code: string; path: string }[]> = { "view-saved-bump-short": [{ code: "bad_shape", path: "/data/rows/1/values" }] };
    for (const entry of builtViews) {
      const result = validateView(entry.view);
      const problems = result.ok ? [] : result.problems.map(({ code, path }) => ({ code, path }));
      expect({ id: entry.id, problems }).toEqual({ id: entry.id, problems: expected[entry.id] ?? [] });
    }
  });
});

describe("charts in the chat", () => {
  it("draws an agent's ditto-view block, opens it larger in the right side, and Back returns to the hill climb", async () => {
    renderWithFakeHost({
      openOnReady: "/hillclimbs/chat/chat-000done",
      chatItems: { "chat-000done": (items) => [...items, { seq: 9, at: "2026-12-04T16:08:00+00:00", kind: "agent", text: VIEW_BLOCK }] },
    });
    const log = await screen.findByRole("log", { name: "Conversation" });
    const message = within(log).getAllByRole("article", { name: "Assistant message" }).at(-1)!;
    await waitFor(() => expect(message).toHaveTextContent("Judges by pairs in order"));
    expect(message.querySelector("pre code")).toBeNull();
    expect(await screen.findByRole("article", { name: "Hill climb" })).toBeInTheDocument();

    const open = within(message).getByRole("button", { name: "Open larger" });
    open.focus();
    click(open);
    const larger = await screen.findByRole("region", { name: "Chart: Judges by pairs in order" });
    const back = within(larger).getByRole("button", { name: "Back to experiment" });
    await waitFor(() => expect(document.activeElement).toBe(back));
    expect(within(larger).queryByRole("button", { name: "Open larger" })).not.toBeInTheDocument();
    expect(screen.queryByRole("article", { name: "Hill climb" })).not.toBeInTheDocument();

    click(back);
    expect(screen.queryByRole("region", { name: "Chart: Judges by pairs in order" })).not.toBeInTheDocument();
    expect(screen.getByRole("article", { name: "Hill climb" })).toBeVisible();
    expect(document.activeElement).toBe(open);
  });

  it("opens the folded experiment panel to show a chart from the chat drawn full", async () => {
    globalThis.localStorage.setItem("golem.hillclimb.experiment-panel", "0");
    renderWithFakeHost({
      openOnReady: "/hillclimbs/chat/chat-000done",
      chatItems: { "chat-000done": (items) => [...items, { seq: 9, at: "2026-12-04T16:08:00+00:00", kind: "agent", text: VIEW_BLOCK }] },
    });
    const log = await screen.findByRole("log", { name: "Conversation" });
    const panel = document.querySelector<HTMLElement>("aside.m-hc-panel")!;
    expect(panel).not.toBeVisible();
    const message = within(log).getAllByRole("article", { name: "Assistant message" }).at(-1)!;
    click(await within(message).findByRole("button", { name: "Open larger" }));
    expect(panel).toBeVisible();
    const larger = within(panel).getByRole("region", { name: "Chart: Judges by pairs in order" });
    expect(within(larger).queryByRole("button", { name: "Open larger" })).not.toBeInTheDocument();
  });

  it("opens a chart from the shown result larger, and Esc goes back", async () => {
    renderWithFakeHost({
      openOnReady: "/hillclimbs/chat/chat-000done",
      experimentResults: (card) => ({ ...fixtures.experimentResults(card), views: [fixtures.AGENT_TABLE_VIEW] }),
    });
    const added = await screen.findByRole("region", { name: "Added by the agent" });
    click(within(added).getByRole("button", { name: "Open larger" }));
    const larger = await screen.findByRole("region", { name: "Chart: Ties per judge" });
    expect(within(larger).getByText("Only the panel ties every rung.")).toBeInTheDocument();
    key(within(larger).getByRole("button", { name: "Back to experiment" }), "Escape");
    expect(screen.queryByRole("region", { name: "Chart: Ties per judge" })).not.toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Added by the agent" })).toBeVisible();
  });
});

describe("the chat agent's chart guide", () => {
  it("is solid-ditto's AGENT_GUIDE", async () => {
    // Node's fs, named so tsc, which has the page's browser types only, leaves it alone; npm test
    // runs in page/.
    const fs = (await import(/* @vite-ignore */ ["node", "fs"].join(":"))) as { readFileSync(path: string, encoding: "utf8"): string };
    expect(fs.readFileSync("../crates/golem/src/chat/view_guide.md", "utf8")).toBe(AGENT_GUIDE.endsWith("\n") ? AGENT_GUIDE : `${AGENT_GUIDE}\n`);
  });
});
