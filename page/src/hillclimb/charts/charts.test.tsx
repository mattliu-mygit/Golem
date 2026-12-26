import { fireEvent as dom, screen, within } from "@testing-library/dom";
import { createSignal, flush } from "solid-js";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as fixtures from "../../fixtures";
import { cleanup, render } from "../../test/render";
import { CLEAR_WIN, NOISE } from "../vizFixtures";
import { armsOf, bestSoFar, climbPoints, itemScoresOf, timelineFromCalls, verdictArms } from "../vizTypes";
import { ClimbHistory } from "./ClimbHistory";
import { ItemArmHeatmap } from "./ItemArmHeatmap";
import { JudgeAgreement } from "./JudgeAgreement";
import { CallDurations, CallsOverTime } from "./RunTimeline";
import { ScoreDistributions } from "./ScoreDistributions";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const click = (element: Element) => (dom.click(element), flush());

const done = fixtures.experimentCards().find((card) => card.experiment_id === "exp-0000done")!;
const results = fixtures.experimentResults(done);
const comparison = results.comparison!;
const ARMS = armsOf(comparison.base, comparison.arms);

describe("the verdict reader", () => {
  it("reads each arm of a verdict and puts each hill climb at its best arm, oldest first", () => {
    expect(verdictArms("labeled vs base: +0.22 (95% range +0.05 to +0.40), beats base\nterse vs base: −0.05 (95% range −0.20 to +0.10), within noise")).toEqual([
      { arm: "labeled", base: "base", delta: 0.22, lo: 0.05, hi: 0.4, clears: "up" },
      { arm: "terse", base: "base", delta: -0.05, lo: -0.2, hi: 0.1, clears: "none" },
    ]);
    expect(verdictArms("no arm shares an item with base")).toEqual([]);
    expect(climbPoints(fixtures.experimentCards()).map((point) => [point.experiment_id, point.arm, point.clears])).toEqual([
      ["exp-00worse1", "fewer", "down"],
      ["exp-00noise1", "checklist", "none"],
      ["exp-0000done", "labeled", "up"],
    ]);
  });

  it("counts succeeded and failed calls in the order they finished", () => {
    const timeline = timelineFromCalls(NOISE.calls_detail);
    expect(timeline).toHaveLength(40);
    expect(timeline.at(-1)).toMatchObject({ succeeded: 39, failed: 1 });
    expect(timeline.map((point) => Date.parse(point.at))).toEqual([...timeline.map((point) => Date.parse(point.at))].sort((a, b) => a - b));
  });
});

describe("Items × arms", () => {
  it("shows each item's mean score per arm, base first, and opens an item's answers on click", () => {
    render(() => <ItemArmHeatmap items={CLEAR_WIN.items} arms={ARMS} every />);
    const table = screen.getByRole("table", { name: "Mean judge score per item and arm" });
    expect(within(table).getAllByRole("columnheader").map((cell) => cell.textContent)).toEqual(["Item", "base", "labeled", "terse"]);
    const rows = within(table).getAllByRole("row").slice(1);
    expect(rows).toHaveLength(12);
    const i04 = rows[3];
    expect(within(i04).getAllByRole("cell").map((cell) => cell.textContent)).toEqual(["3.5", "4.0", "3.0"]);

    const button = within(i04).getByRole("button", { name: "i04" });
    expect(button).toHaveAttribute("aria-expanded", "false");
    click(i04.querySelector("td")!);
    expect(button).toHaveAttribute("aria-expanded", "true");
    const answers = screen.getByRole("region", { name: "Answers for i04" });
    expect(answers).toHaveTextContent("i04 · slack · judges differ by up to 3");
    expect(answers).toHaveTextContent("base judges 2, 5 · mean 3.5");
    expect(answers).toHaveTextContent("labeled judges 4, 4 · mean 4.0");

    click(button);
    expect(screen.queryByRole("region", { name: "Answers for i04" })).not.toBeInTheDocument();
  });

  it("says when it has only the most-disagreed items, and marks an arm with no score", () => {
    const { items, every } = itemScoresOf({ ...results, item_scores: undefined });
    render(() => <ItemArmHeatmap items={[...items, { item: "i99", source: "slack", scores: { base: [3, 3] } }]} arms={ARMS} every={every} />);
    expect(screen.getByText(/Only the 3 items the judges disagreed on most/)).toBeInTheDocument();
    const i99 = screen.getByRole("button", { name: "i99" }).closest("tr")!;
    expect(within(i99).getAllByRole("cell").map((cell) => cell.textContent)).toEqual(["3.0", "—", "—"]);
  });
});

describe("Items × arms, read in either theme", () => {
  it("writes every score in the theme's text color on a cell no darker than 36% of it", () => {
    // At 36% of the text color, the text keeps 4.5:1 against the cell in the light and dark themes;
    // switching to the background color on darker cells left both colors under 4.5:1 there.
    render(() => <ItemArmHeatmap items={[{ item: "i1", source: "slack", scores: { base: [1, 1], labeled: [3, 3], terse: [5, 5] } }]} arms={ARMS} every />);
    const cells = [...document.querySelectorAll<HTMLElement>(".m-heat td")];
    const shades = cells.map((cell) => Number(/(\d+)%/.exec(cell.getAttribute("style") ?? "")?.[1]));
    expect(shades).toEqual([4, 20, 36]);
    for (const cell of cells) expect(cell.className).toBe("");
  });
});

/**
 * A ResizeObserver that reports every observed element `width` wide, as a box that wide lays out;
 * `observe` and `disconnect` hear of each call.
 */
function boxesAre(width: number, disconnect: () => void = () => {}, observe: (target: Element) => void = () => {}) {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(private readonly report: ResizeObserverCallback) {}
      observe(target: Element) {
        observe(target);
        this.report([{ target, contentRect: { width } } as unknown as ResizeObserverEntry], this as unknown as ResizeObserver);
      }
      unobserve() {}
      disconnect() {
        disconnect();
      }
    },
  );
}

describe("Scores per arm, at its box's width", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("lays the chart out at its box's width, so its text stays 12 px, with the notes beside each row", () => {
    boxesAre(900);
    render(() => <ScoreDistributions items={CLEAR_WIN.items} comparison={comparison} every />);
    flush();
    const chart = screen.getByRole("group", { name: "Each item's score per arm against base" });
    // Never wider than 640, the width it reads best at.
    expect(chart.getAttribute("viewBox")).toMatch(/^0 0 640 /);
    const note = within(chart).getByText("+0.22 beats base");
    expect(Number(note.getAttribute("x"))).toBeGreaterThan(400);
  });

  it("stops watching its box once it is gone", () => {
    const disconnect = vi.fn();
    boxesAre(900, disconnect);
    render(() => <ScoreDistributions items={CLEAR_WIN.items} comparison={comparison} every />);
    flush();
    expect(disconnect).not.toHaveBeenCalled();
    cleanup();
    expect(disconnect).toHaveBeenCalledOnce();
  });

  it.each([330, 200])("puts the notes under each row in a %i px box rather than shrinking the text, and keeps them inside it", (width) => {
    boxesAre(width);
    render(() => <ScoreDistributions items={CLEAR_WIN.items} comparison={comparison} every />);
    flush();
    const chart = screen.getByRole("group", { name: "Each item's score per arm against base" });
    expect(chart.getAttribute("viewBox")).toMatch(new RegExp(`^0 0 ${width} `));
    const row = chart.querySelector('[data-arm="labeled"]')!;
    const axis = row.querySelector(".m-viz-axis")!;
    const mean = within(row as HTMLElement).getByText(/^mean /);
    const note = within(row as HTMLElement).getByText("+0.22 beats base");
    // The mean starts at the box's left edge; the difference ends where the axis ends, inside the box.
    expect(mean).toHaveAttribute("x", "0");
    expect(note).toHaveAttribute("text-anchor", "end");
    expect(note.getAttribute("x")).toBe(axis.getAttribute("x2"));
    expect(Number(note.getAttribute("x"))).toBeLessThanOrEqual(width);
    for (const text of [mean, note]) expect(Number(text.getAttribute("y"))).toBeGreaterThan(Number(axis.getAttribute("y1")));
    for (const dot of row.querySelectorAll("circle")) expect(Number(dot.getAttribute("cx"))).toBeLessThanOrEqual(width);
  });

  it("in a box too narrow for the mean and a long base name side by side, puts the difference on a line under the mean", () => {
    const base = "current-review-skill";
    const renamed = { ...comparison, base };
    const items = CLEAR_WIN.items.map((row) => {
      const { [comparison.base]: scores, ...rest } = row.scores;
      return { ...row, scores: { ...rest, [base]: scores } };
    });
    boxesAre(170);
    render(() => <ScoreDistributions items={items} comparison={renamed} every />);
    flush();
    const chart = screen.getByRole("group", { name: `Each item's score per arm against ${base}` });
    const row = chart.querySelector('[data-arm="labeled"]')! as HTMLElement;
    const mean = within(row).getByText(/^mean /);
    const note = within(row).getByText(`+0.22 beats ${base}`);
    // Both start at the box's left edge, the difference a line lower, so neither covers the other.
    expect(mean).toHaveAttribute("x", "0");
    expect(note).toHaveAttribute("x", "0");
    expect(note).toHaveAttribute("text-anchor", "start");
    expect(Number(note.getAttribute("y"))).toBeGreaterThanOrEqual(Number(mean.getAttribute("y")) + 14);
    // The row grows by that line, so the next row's dots stay clear of it.
    const next = chart.querySelector('[data-arm="terse"]')!;
    const nextTop = Math.min(...[...next.querySelectorAll("circle")].map((dot) => Number(dot.getAttribute("cy")) - 4.2));
    expect(nextTop).toBeGreaterThan(Number(note.getAttribute("y")));
  });
  it.each([
    { base: "W".repeat(16), lines: 2, why: "wide letters the estimate would fit on one line" },
    { base: "i".repeat(20), lines: 1, why: "narrow letters the estimate would push to two lines" },
  ])("measures the notes where it can, so a base name of $why takes $lines line(s)", ({ base, lines }) => {
    // A canvas that draws W 12 px wide, i 3 px, and every other character 5 px.
    const fonts: string[] = [];
    vi.stubGlobal(
      "OffscreenCanvas",
      class {
        getContext() {
          return {
            set font(font: string) {
              fonts.push(font);
            },
            measureText: (text: string) => ({ width: [...text].reduce((sum, char) => sum + (char === "W" ? 12 : char === "i" ? 3 : 5), 0) }),
          };
        }
      },
    );
    const renamed = { ...comparison, base };
    const items = CLEAR_WIN.items.map((row) => {
      const { [comparison.base]: scores, ...rest } = row.scores;
      return { ...row, scores: { ...rest, [base]: scores } };
    });
    boxesAre(300);
    render(() => <ScoreDistributions items={items} comparison={renamed} every />);
    flush();
    expect(fonts.length).toBeGreaterThan(0);
    for (const font of fonts) expect(font).toMatch(/^12px /);
    const row = screen.getByRole("group", { name: `Each item's score per arm against ${base}` }).querySelector('[data-arm="labeled"]')! as HTMLElement;
    const mean = within(row).getByText(/^mean /);
    const note = within(row).getByText(`+0.22 beats ${base}`);
    if (lines === 2) {
      expect(note).toHaveAttribute("x", "0");
      expect(Number(note.getAttribute("y"))).toBeGreaterThan(Number(mean.getAttribute("y")));
    } else {
      expect(note).toHaveAttribute("text-anchor", "end");
      expect(note.getAttribute("y")).toBe(mean.getAttribute("y"));
    }
  });
});

/** Each chart besides Scores per arm, drawn alone, with the name of its drawing and its widest width. */
const SIZED = [
  { name: "Climb so far", chart: "Each hill climb's best arm against its base, oldest first", widest: 640, draw: () => <ClimbHistory points={climbPoints(fixtures.experimentCards())} onOpen={() => {}} /> },
  { name: "Calls over time", chart: "Calls succeeded and failed over time", widest: 640, draw: () => <CallsOverTime timeline={NOISE.timeline} calls={NOISE.calls_detail} /> },
  { name: "Call durations", chart: "How long calls took", widest: 640, draw: () => <CallDurations calls={CLEAR_WIN.calls_detail} /> },
  { name: "Judge 1 vs judge 2", chart: "Judge 1's score against judge 2's per answer", widest: 300, draw: () => <JudgeAgreement items={CLEAR_WIN.items} arms={ARMS} every /> },
];

/** Every x a drawing places a mark or a word at. */
const xs = (chart: Element) =>
  [...chart.querySelectorAll("text, circle, line, rect")].flatMap((mark) => ["x", "cx", "x1", "x2"].map((name) => mark.getAttribute(name)).filter((value) => value !== null).map(Number));

describe.each(SIZED)("$name, at its box's width", ({ chart, widest, draw }) => {
  afterEach(() => vi.unstubAllGlobals());

  it("lays out at a narrow box's width, so its text stays 12 px, with every mark inside the box", () => {
    boxesAre(260);
    render(draw);
    flush();
    const drawing = screen.getByRole("group", { name: chart });
    expect(drawing.getAttribute("viewBox")).toMatch(/^0 0 260 /);
    const placed = xs(drawing);
    expect(placed.length).toBeGreaterThan(0);
    for (const x of placed) expect(x).toBeLessThanOrEqual(260);
  });

  it(`lays out no wider than ${widest} in a wide box`, () => {
    boxesAre(900);
    render(draw);
    flush();
    expect(screen.getByRole("group", { name: chart }).getAttribute("viewBox")).toMatch(new RegExp(`^0 0 ${widest} `));
  });

  it("stops watching its box once it is gone", () => {
    const disconnect = vi.fn();
    boxesAre(900, disconnect);
    render(draw);
    flush();
    expect(disconnect).not.toHaveBeenCalled();
    cleanup();
    expect(disconnect).toHaveBeenCalledOnce();
  });
});

describe("A chart whose box comes later", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("watches the box it draws once it has something to draw, and each box it draws again in place of the last", () => {
    const disconnect = vi.fn();
    const observe = vi.fn();
    boxesAre(300, disconnect, observe);
    const [points, setPoints] = createSignal<ReturnType<typeof climbPoints>>([]);
    render(() => <ClimbHistory points={points()} onOpen={() => {}} />);
    expect(screen.getByText("No hill climb has a result yet.")).toBeInTheDocument();
    expect(observe).not.toHaveBeenCalled();
    const chart = () => screen.getByRole("group", { name: "Each hill climb's best arm against its base, oldest first" });
    setPoints(climbPoints(fixtures.experimentCards()));
    flush();
    expect(chart().getAttribute("viewBox")).toMatch(/^0 0 300 /);
    expect(observe).toHaveBeenLastCalledWith(chart().parentElement);
    setPoints([]);
    flush();
    setPoints(climbPoints(fixtures.experimentCards()));
    flush();
    // The new box is watched, and the watch on the old one ended.
    expect(observe).toHaveBeenCalledTimes(2);
    expect(observe).toHaveBeenLastCalledWith(chart().parentElement);
    expect(disconnect).toHaveBeenCalledOnce();
  });
});

describe("Scores per arm", () => {
  it("draws a dot per item in each arm's row, with each arm's range in its color and words", () => {
    render(() => <ScoreDistributions items={CLEAR_WIN.items} comparison={comparison} every />);
    const chart = screen.getByRole("group", { name: "Each item's score per arm against base" });
    const rows = [...chart.querySelectorAll("[data-arm]")];
    expect(rows.map((row) => row.getAttribute("data-arm"))).toEqual(["base", "labeled", "terse"]);
    expect(rows.map((row) => row.querySelectorAll("circle").length)).toEqual([12, 12, 12]);
    expect(rows[1].querySelector(".m-viz-range")).toHaveClass("m-viz-up");
    expect(rows[2].querySelector(".m-viz-range")).toHaveClass("m-viz-none");
    expect(within(rows[1] as HTMLElement).getByText("+0.22 beats base")).toHaveClass("m-good");
    expect(within(rows[2] as HTMLElement).getByText("−0.05 within noise")).toHaveClass("m-quiet");
    expect(rows[0].querySelector(".m-viz-range")).toBeNull();
  });

  it("picks an item in every row on a click and lets it go on another", () => {
    render(() => <ScoreDistributions items={CLEAR_WIN.items} comparison={comparison} every />);
    const dot = screen.getByRole("button", { name: "i04: labeled 4.0" });
    click(dot);
    expect(screen.getAllByRole("button", { name: /^i04: / }).map((found) => found.getAttribute("aria-pressed"))).toEqual(["true", "true", "true"]);
    expect(screen.getByRole("status")).toHaveTextContent("i04 · slack: base 3.5 · labeled 4.0 · terse 3.0");
    click(dot);
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
    expect(dot).toHaveAttribute("aria-pressed", "false");
  });
});

describe("Judge 1 vs judge 2", () => {
  it("says how often the judges agreed and lists the answers at a circle on click", () => {
    render(() => <JudgeAgreement items={CLEAR_WIN.items} arms={ARMS} every />);
    expect(screen.getByText(/The judges gave the same score on 21 of 36 answers, and were within one point on 34\./)).toBeInTheDocument();
    const apart = screen.getByRole("button", { name: "Judge 1 2, judge 2 5: 1 answer" });
    click(apart);
    expect(apart).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("region", { name: "Answers judge 1 scored 2 and judge 2 5" })).toHaveTextContent("i04 base");
    click(apart);
    expect(screen.queryByRole("region", { name: "Answers judge 1 scored 2 and judge 2 5" })).not.toBeInTheDocument();
  });
});

describe("Run", () => {
  it("counts calls over time, failed in red, and reads the counts where the chart is clicked", () => {
    render(() => <CallsOverTime timeline={NOISE.timeline} calls={NOISE.calls_detail} />);
    expect(screen.getByText("1 failed")).toHaveClass("m-failed");
    expect(screen.getByText(/^39 succeeded/)).toBeInTheDocument();
    expect(screen.getByRole("group", { name: "Calls succeeded and failed over time" }).querySelector("path.m-viz-down")).not.toBeNull();
    const moments = screen.getAllByRole("button", { name: /^At / });
    expect(moments).toHaveLength(40);
    click(moments[9]);
    expect(screen.getByRole("status")).toHaveTextContent(/in: \d+ succeeded · [01] failed/);
    expect(screen.getByRole("status")).toHaveTextContent(`${NOISE.timeline[9].succeeded} succeeded`);
    click(moments[9]);
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });

  it("bins how long calls took and says what a clicked bar holds", () => {
    render(() => <CallDurations calls={CLEAR_WIN.calls_detail} />);
    const bars = screen.getAllByRole("button", { name: / to .*: \d+ calls?/ });
    const counts = bars.map((bar) => Number(/: (\d+) calls?/.exec(bar.getAttribute("aria-label")!)![1]));
    expect(counts.reduce((sum, count) => sum + count, 0)).toBe(72);
    const fullest = bars[counts.indexOf(Math.max(...counts))];
    click(fullest);
    expect(fullest).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("status")).toHaveTextContent(new RegExp(`^${Math.max(...counts)} calls took .*: (draft|judge) \\d+.* · slowest (draft|judge)-`));
  });

  it("says so when no call has finished", () => {
    render(() => <CallsOverTime timeline={[]} calls={[]} />);
    expect(screen.getByText("No call has finished yet.")).toBeInTheDocument();
  });
});

describe("Climb so far", () => {
  it("puts each finished hill climb in order at its best arm, each in its own color with its words, and opens one on click", () => {
    const onOpen = vi.fn();
    render(() => <ClimbHistory points={climbPoints(fixtures.experimentCards())} onOpen={onOpen} />);
    const points = screen.getAllByRole("button", { name: /Open it$/ });
    // Numbered by place among every hill climb, oldest first: the failed one, 3, has no point.
    expect(points.map((point) => point.getAttribute("aria-label"))).toEqual([
      "1. Do fewer rules keep drafts in your voice?: fewer −0.38, worse than base. Open it",
      "2. Does a checklist help drafts reach your point?: checklist +0.11, within noise. Open it",
      "4. Do past replies help drafts sound like you?: labeled +0.22, beats base. Open it",
    ]);
    const colors = points.map((point) => point.querySelector("circle")?.getAttribute("class"));
    expect(colors).toEqual(["m-viz-mark m-climb-c0", "m-viz-mark m-climb-c1", "m-viz-mark m-climb-c3"]);
    expect(new Set(colors).size).toBe(points.length);
    expect(points.map((point) => point.querySelector(".m-viz-range")?.getAttribute("class"))).toEqual(["m-viz-range m-climb-c0", "m-viz-range m-climb-c1", "m-viz-range m-climb-c3"]);
    // Words beside each point, so its meaning doesn't rest on its color.
    expect(points.map((point) => [...point.querySelectorAll("text")].map((text) => text.textContent))).toEqual([
      ["worse", "−0.38", "1"],
      ["within", "+0.11", "2"],
      ["beats", "+0.22", "4"],
    ]);
    click(points[1]);
    expect(onOpen).toHaveBeenCalledWith("exp-00noise1");
  });

  it("joins the hill climbs in order and steps the best so far up only when one beats it", () => {
    render(() => <ClimbHistory points={climbPoints(fixtures.experimentCards())} onOpen={() => {}} />);
    const chart = screen.getByRole("group", { name: "Each hill climb's best arm against its base, oldest first" });
    expect(chart.querySelector("path.m-viz-trend")?.getAttribute("d")).toMatch(/^M[\d.]+,[\d.]+ L[\d.]+,[\d.]+ L[\d.]+,[\d.]+$/);
    const best = chart.querySelector("path.m-viz-best")?.getAttribute("d") ?? "";
    // −0.38, then +0.11 beats it, then +0.22: up twice, each step higher on the chart.
    const heights = [...best.matchAll(/V([\d.]+)/g)].map((found) => Number(found[1]));
    expect(heights).toHaveLength(2);
    expect(heights[1]).toBeLessThan(heights[0]);
    expect(screen.getByText("best so far")).toBeInTheDocument();
    const points = climbPoints(fixtures.experimentCards());
    expect(bestSoFar(points)).toEqual([-0.38, 0.11, 0.22]);
    expect(bestSoFar([...points].reverse())).toEqual([0.22, 0.22, 0.22]);
  });

  it("marks the picked hill climb and names what a click does", () => {
    render(() => <ClimbHistory points={climbPoints(fixtures.experimentCards())} picked="exp-00noise1" action="Show it below" onOpen={() => {}} />);
    const points = screen.getAllByRole("button", { name: /Show it below$/ });
    expect(points.map((point) => point.getAttribute("aria-pressed"))).toEqual(["false", "true", "false"]);
    expect(screen.getByText(/Click one to show it below\./)).toBeInTheDocument();
  });
});
