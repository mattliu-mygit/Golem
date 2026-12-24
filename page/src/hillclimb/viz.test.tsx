import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { renderWithFakeHost } from "../test/connect";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const click = (element: Element) => (dom.click(element), flush());

const result = () => screen.findByRole("region", { name: "Result" });


describe("the result's charts", () => {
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
    // The fold reads experiment-calls as it opens.
    expect(await within(shown).findByRole("group", { name: "Calls succeeded and failed over time" })).toBeInTheDocument();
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
