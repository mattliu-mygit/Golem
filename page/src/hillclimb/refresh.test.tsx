import { describe, expect, it } from "vitest";
import { fireEvent, screen, waitFor } from "@testing-library/dom";
import { flush } from "solid-js";
import { renderWithFakeHost } from "../test/connect";

describe("a refresh", () => {
  it("keeps a heatmap row open across a refresh", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/exp-0000done" });
    const table = await screen.findByRole("table", { name: "Mean judge score per item and arm" });
    const first = table.querySelector("tbody tr button") as HTMLButtonElement;
    fireEvent.click(first);
    flush();
    expect(first).toHaveAttribute("aria-expanded", "true");
    const before = host.calls().length;
    // A change the notice doesn't name reads everything again.
    host.changed(null);
    await waitFor(() => expect(host.calls().length).toBeGreaterThan(before));
    await new Promise((r) => setTimeout(r, 50));
    const again = screen.getByRole("table", { name: "Mean judge score per item and arm" }).querySelector("tbody tr button") as HTMLButtonElement;
    expect(again).toHaveAttribute("aria-expanded", "true");
  });
});
