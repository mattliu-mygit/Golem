import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { renderWithFakeHost } from "../test/connect";
import { dollarWords, tokenWords } from "./Cost";

const click = (element: Element) => (dom.click(element), flush());
const fold = (panel: HTMLElement) => within(panel).getByRole("button", { name: /Estimate by step/ });

describe("a hill climb's cost", () => {
  it("shows a draft's estimate, labeled as one, with each step's breakdown and the assumptions in a fold, and Start stays enabled", async () => {
    renderWithFakeHost({ openOnReady: "/hillclimbs/exp-000draft" });
    const panel = await screen.findByRole("region", { name: "Cost" });
    expect(panel).toHaveTextContent(
      "Estimate, not a quote: 40 model calls, about 62k–310k tokens; $0.31–$1.42 at API list prices for 24 of them; 16 are billed by Devin in ACUs, not estimated.",
    );
    // A draft has spent nothing, so there is no actual and no Actual column.
    expect(panel).not.toHaveTextContent("Actual");
    expect(screen.getByRole("button", { name: "Start" })).toBeEnabled();

    click(fold(panel));
    const table = within(panel).getByRole("table", { name: "Each step's estimate" });
    const rows = within(table)
      .getAllByRole("row")
      .slice(1)
      .map((row) => [...row.children].map((cell) => cell.textContent));
    expect(rows).toEqual([
      ["draft", "claude claude-sonnet-5", "24", "36k–45k", "7.2k–90k", "$0.31–$1.42"],
      ["judge", "devin claude-opus-5-5-medium", "16", "17k–135k", "1.6k–40k", "no dollar figure"],
    ]);
    expect(within(panel).getByRole("list", { name: "Pricing" })).toHaveTextContent("judge: billed by Devin in ACUs, not estimated.");
    expect(within(panel).getByRole("list", { name: "Pricing" })).toHaveTextContent("Output: 300–3k per call, Golem's default");
    expect(within(panel).getByRole("list", { name: "Assumptions" })).toHaveTextContent("bills that plan instead");
  });

  it("folds a started hill climb's cost to one line of what it spent, with the actual beside the estimate its start confirmed inside, open across a refresh", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/exp-0000done" });
    const panel = await screen.findByRole("region", { name: "Cost" });
    const line = within(panel).getByRole("button", { name: /^Cost · / });
    expect(line).toHaveTextContent("Cost · $0.58 for the 24 of 40 calls that reported it · estimate");
    click(line);
    expect(panel).toHaveTextContent("Estimate, not a quote: 40 model calls");
    expect(panel).toHaveTextContent(
      "Actual: $0.58 (Claude Code's figure at API prices) and 50k tokens for the 24 of 40 finished calls that reported usage; only Claude reports it to Golem.",
    );
    click(fold(panel));
    const table = within(panel).getByRole("table", { name: "Each step's estimate and what it spent" });
    const actuals = within(table)
      .getAllByRole("row")
      .map((row) => row.lastElementChild?.textContent);
    expect(actuals).toEqual(["Actual", "$0.58, 50k tokens", "not reported"]);

    const before = host.calls().length;
    // A change the notice doesn't name reads everything again.
    host.changed(null);
    await waitFor(() => expect(host.calls().length).toBeGreaterThan(before));
    await new Promise((resolve) => setTimeout(resolve, 50));
    flush();
    expect(fold(screen.getByRole("region", { name: "Cost" }))).toHaveAttribute("aria-expanded", "true");
    expect(within(screen.getByRole("region", { name: "Cost" })).getByRole("button", { name: /^Cost · / })).toHaveAttribute("aria-expanded", "true");
  });

  it("writes tokens and dollars as Golem's summaries do", () => {
    expect([850, 3000, 3100, 31_400, 1_200_000].map(tokenWords)).toEqual(["850", "3k", "3.1k", "31k", "1.2M"]);
    expect([0.004, 0.42, 120.4].map(dollarWords)).toEqual(["under $0.01", "$0.42", "$120"]);
  });
});
