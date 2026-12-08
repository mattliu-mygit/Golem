import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import { renderWithFakeHost } from "../test/connect";
import { setViz } from "./vizVariant";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const click = (element: Element) => (dom.click(element), flush());

const result = () => screen.findByRole("region", { name: "Result" });

afterEach(() => {
  setViz("A");
  flush();
  history.replaceState(null, "", "/");
});

describe("the result's charts, layout A", () => {
  it("shows scores per arm and items × arms under the arm ranges, and folds the judges and the run with their counts", async () => {
    renderWithFakeHost({ openOnReady: "/hillclimbs/exp-0000done" });
    const shown = await result();
    expect(within(shown).getByRole("list", { name: "Each arm against base" })).toBeInTheDocument();
    expect(within(shown).getByRole("region", { name: "Scores per arm" })).toHaveTextContent("Scores per arm · 12 items");
    expect(within(shown).getByRole("region", { name: "Items × arms" })).toHaveTextContent("12 items × 3 arms");
    const judges = within(shown).getByRole("button", { name: /Judge 1 vs judge 2 · 36 answers/ });
    const run = within(shown).getByRole("button", { name: /Run · 72 calls/ });
    expect(judges).toHaveAttribute("aria-expanded", "false");
    click(run);
    expect(within(shown).getByRole("group", { name: "Calls succeeded and failed over time" })).toBeInTheDocument();
    expect(within(shown).getByText(/^72 succeeded/)).toBeInTheDocument();
  });

  it("opens an item's answers from items × arms", async () => {
    renderWithFakeHost({ openOnReady: "/hillclimbs/exp-00noise1" });
    const items = within(await result()).getByRole("region", { name: "Items × arms" });
    const n08 = within(items).getByRole("button", { name: "n08" });
    expect(within(n08.closest("tr")!).getAllByRole("cell").map((cell) => cell.textContent)).toEqual(["3.0", "—"]);
    click(n08);
    expect(within(items).getByRole("region", { name: "Answers for n08" })).toHaveTextContent("checklist no score");
  });
});

describe("the result's charts, layout B", () => {
  it("switches between the summary and a grid of every chart", async () => {
    setViz("B");
    flush();
    renderWithFakeHost({ openOnReady: "/hillclimbs/exp-00noise1" });
    const shown = await result();
    const summary = within(shown).getByRole("button", { name: "Summary" });
    expect(summary).toHaveAttribute("aria-pressed", "true");
    expect(within(shown).getByRole("list", { name: "Each arm against base" })).toBeInTheDocument();
    expect(within(shown).queryByRole("region", { name: "Scores per arm" })).not.toBeInTheDocument();

    click(within(shown).getByRole("button", { name: "Charts · 4" }));
    expect(within(shown).queryByRole("list", { name: "Each arm against base" })).not.toBeInTheDocument();
    for (const name of ["Scores per arm", "Items × arms", "Judge 1 vs judge 2", "Run"]) expect(within(shown).getByRole("region", { name })).toBeInTheDocument();
    expect(within(shown).getByText("1 failed")).toHaveClass("m-failed");
    // Install's line stays outside the switch, so nothing to act on lives only in one view.
    expect(within(shown).getByText(/No arm cleared the accept rule/)).toBeInTheDocument();
  });
});

describe("the result's charts, layout C", () => {
  it("shows one chart at a time, picked from a row of names", async () => {
    setViz("C");
    flush();
    renderWithFakeHost({ openOnReady: "/hillclimbs/exp-0000done" });
    const charts = within(await result()).getByRole("region", { name: "Charts" });
    const picker = within(charts).getByRole("group", { name: "Chart" });
    expect(within(picker).getAllByRole("button").map((button) => button.textContent)).toEqual(["Scores per arm", "Items × arms", "Judge 1 vs judge 2", "Run"]);
    expect(within(picker).getByRole("button", { name: "Scores per arm" })).toHaveAttribute("aria-pressed", "true");
    expect(within(charts).getByRole("group", { name: "Each item's score per arm against base" })).toBeInTheDocument();

    click(within(picker).getByRole("button", { name: "Judge 1 vs judge 2" }));
    expect(within(charts).queryByRole("group", { name: "Each item's score per arm against base" })).not.toBeInTheDocument();
    expect(within(charts).getByText(/same score on 21 of 36 answers/)).toBeInTheDocument();
  });
});

describe("the dev layout switcher", () => {
  it("opens on click, changes the layout and the URL, and closes on Esc", async () => {
    renderWithFakeHost({ openOnReady: "/hillclimbs/exp-0000done" });
    await result();
    const tab = screen.getByRole("button", { name: "Layout A" });
    expect(screen.queryByRole("radio")).not.toBeInTheDocument();
    click(tab);
    expect(tab).toHaveAttribute("aria-expanded", "true");
    click(screen.getByRole("radio", { name: /^B · Charts view/ }));
    expect(await screen.findByRole("button", { name: "Charts · 4" })).toBeInTheDocument();
    expect(new URLSearchParams(location.search).get("viz")).toBe("B");
    expect(screen.getByRole("button", { name: "Layout B" })).toBeInTheDocument();

    dom.keyDown(document, { key: "Escape" });
    flush();
    expect(screen.queryByRole("radio")).not.toBeInTheDocument();
  });
});

describe("a chat's climb on the Hill climbs list", () => {
  it("shows the chat's finished hill climbs at their best arms in its group and opens one on click", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs" });
    const group = await screen.findByRole("region", { name: "Do past replies help drafts sound like me?" });
    click(group.querySelector(".m-hc-group-head")!);
    const climb = within(group).getByRole("region", { name: "Climb" });
    const points = within(climb).getAllByRole("button", { name: /Open it$/ });
    expect(points).toHaveLength(3);
    click(points[0]);
    expect(await screen.findByRole("heading", { name: "Do fewer rules keep drafts in your voice?" })).toBeInTheDocument();
    await waitFor(() => expect(host.calls()).toContainEqual(["experiment-results", "--item", "exp-00worse1"]));
    expect(within(await result()).getByRole("region", { name: "Scores per arm" })).toHaveTextContent("−0.38 worse than base");
  });
});

describe("items × arms from item_scores", () => {
  it("draws every item experiment-results scores, not only the most disagreed", async () => {
    renderWithFakeHost({ openOnReady: "/hillclimbs/exp-0000done" });
    const items = within(await result()).getByRole("region", { name: "Items × arms" });
    // experiment-results lists 2 most-disagreed items and all 12 in item_scores.
    expect(within(items).getAllByRole("row").slice(1)).toHaveLength(12);
    expect(within(items).getByRole("button", { name: "i09" })).toBeInTheDocument();
    expect(within(items).queryByText(/disagreed on most/)).not.toBeInTheDocument();
  });
});
