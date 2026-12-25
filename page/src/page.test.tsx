import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { renderWithFakeHost } from "./test/connect";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
};

const START = [["providers"], ["experiments"], ["chats"]];

describe("Golem's page with the fake host", () => {
  it("starts on the hill climbs, read after ready, with the last provider check for the sidebar", async () => {
    const host = renderWithFakeHost();
    await waitFor(() => expect(host.calls()).toEqual(START));
    expect(host.received[0]).toEqual({ version: 2, type: "ready" });
    expect(await screen.findByRole("button", { name: "Hill climbs" })).toHaveAttribute("aria-current", "page");
  });

  it("reads again when Prompting Time says the state folder changed", async () => {
    const host = renderWithFakeHost();
    await waitFor(() => expect(host.calls()).toEqual(START));
    // The run database changed: the lists, not the provider check.
    host.changed(["runs-changed"]);
    await waitFor(() => expect(host.calls()).toEqual([...START, ["experiments"], ["chats"]]));
    // A change the notice doesn't name: everything.
    host.changed(null);
    await waitFor(() => expect(host.calls()).toEqual([...START, ["experiments"], ["chats"], ...START]));
  });

  it("checks every provider from the providers page", async () => {
    const host = renderWithFakeHost({ openOnReady: "/providers" });
    expect(await screen.findByText("Not checked yet")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Check providers" }));
    expect(await screen.findByText("Codex")).toBeInTheDocument();
    expect(host.calls()).toContainEqual(["check-providers"]);
    const codex = screen.getByText("Codex").closest("li")!;
    expect(within(codex).getByText("Signed out")).toBeInTheDocument();
    expect(within(codex).getByText("Not logged in")).toBeInTheDocument();
    expect(screen.getByText(/^Checked /)).toBeInTheDocument();
  });

  it("leaves out the W&B and OpenAI rows a check saved before Golem dropped them", async () => {
    renderWithFakeHost({ openOnReady: "/providers" });
    fireEvent.click(await screen.findByRole("button", { name: "Check providers" }));
    expect(await screen.findByText("Cursor")).toBeInTheDocument();
    expect(screen.queryByText("W&B Inference")).not.toBeInTheDocument();
  });
});
