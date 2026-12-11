import { fireEvent as dom, screen, waitFor } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { renderWithFakeHost } from "./test/connect";

const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
  input: (element: Element, value: string) => (dom.input(element, { target: { value } }), flush()),
};

// After an action the page holds its buttons disabled for a moment, so a test waits for the next
// button it presses to be enabled.
const enabled = (name: string) =>
  waitFor(
    () => {
      const button = screen.getByRole("button", { name });
      expect(button).toBeEnabled();
      return button;
    },
    { timeout: 2_000 },
  );

const openReview = () => renderWithFakeHost({ confirm: vi.fn(() => true), openOnReady: "/runs/run-review01" });

describe("reviewing a proposal", () => {
  it("promotes the selected proposal through Prompting Time's confirmation, naming the revision read", async () => {
    const confirm = vi.fn(() => true);
    const host = renderWithFakeHost({ confirm, openOnReady: "/runs/run-review01" });
    fireEvent.click(await enabled("Promote"));

    await waitFor(() => expect(confirm).toHaveBeenCalledWith("promote", ["--item", "run-review01", "--revision", "1"]));
    expect(await screen.findByText(/Review · Promoted/)).toBeInTheDocument();
    expect(screen.getByRole("list", { name: "Promoted files" })).toHaveTextContent("update outcome/CLAUDE.md: written");
    expect(host.calls().filter((call) => call[0] === "run").length).toBeGreaterThan(1);
  });

  it("shows which files a partial promotion didn't write", async () => {
    renderWithFakeHost({ confirm: () => true, openOnReady: "/runs/run-review01", partialPromotion: true });
    fireEvent.click(await enabled("Promote"));

    expect(await screen.findByText(/Review · Partly promoted/)).toBeInTheDocument();
    expect(screen.getByRole("list", { name: "Promoted files" })).toHaveTextContent("update outcome/AGENTS.md: not written (disk full)");
  });

  it("saves an edited draft with the whole bundle, then promotes it with the draft's revision", async () => {
    const host = openReview();
    fireEvent.click(await enabled("Edit"));
    fireEvent.input(screen.getByLabelText("outcome/CLAUDE.md"), "Run the tests twice.");
    fireEvent.click(await enabled("Save draft"));

    await waitFor(() =>
      expect(host.calls()).toContainEqual(["save-draft", "--item", "run-review01", "--revision", "1", JSON.stringify({ "outcome/CLAUDE.md": "Run the tests twice." })]),
    );
    expect(await screen.findByText("Promote writes your edited draft, which no evaluator scored.")).toBeInTheDocument();
    fireEvent.click(await enabled("Promote"));
    await waitFor(() => expect(host.calls()).toContainEqual(["promote", "--item", "run-review01", "--revision", "2", "--draft-revision", "draft-1"]));
  });

  it("keeps the typed draft when another window saved one while editing, until the user loads theirs or saves over it", async () => {
    const host = openReview();
    fireEvent.click(await enabled("Edit"));
    fireEvent.input(screen.getByLabelText("outcome/CLAUDE.md"), "Run the tests twice.");
    const reads = host.calls().filter((call) => call[0] === "run").length;
    host.anotherWindowSavesDraft("run-review01", { "outcome/CLAUDE.md": "Their text." });
    await waitFor(() => expect(host.calls().filter((call) => call[0] === "run").length).toBeGreaterThan(reads));
    await new Promise((resolve) => setTimeout(resolve, 50));
    flush();

    // Save draft names the revision the editor opened on, so Golem refuses it.
    fireEvent.click(await enabled("Save draft"));
    expect(await screen.findByRole("alert")).toHaveTextContent("The draft changed while you were editing");
    expect(host.calls()).toContainEqual(["save-draft", "--item", "run-review01", "--revision", "1", JSON.stringify({ "outcome/CLAUDE.md": "Run the tests twice." })]);
    expect(screen.getByLabelText("outcome/CLAUDE.md")).toHaveValue("Run the tests twice.");
    expect(screen.queryByRole("button", { name: "Save draft" })).not.toBeInTheDocument();

    // Save mine anyway saves the typed text over the other window's draft.
    fireEvent.click(await enabled("Save mine anyway"));
    await waitFor(() =>
      expect(host.calls()).toContainEqual([
        "save-draft",
        "--item",
        "run-review01",
        "--revision",
        "2",
        "--draft-revision",
        "draft-1",
        JSON.stringify({ "outcome/CLAUDE.md": "Run the tests twice." }),
      ]),
    );
    await waitFor(() => expect(screen.queryByLabelText("outcome/CLAUDE.md")).not.toBeInTheDocument());
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("loads the draft another window saved while editing in place of the typed text", async () => {
    const host = openReview();
    fireEvent.click(await enabled("Edit"));
    fireEvent.input(screen.getByLabelText("outcome/CLAUDE.md"), "Run the tests twice.");
    const reads = host.calls().filter((call) => call[0] === "run").length;
    host.anotherWindowSavesDraft("run-review01", { "outcome/CLAUDE.md": "Their text." });
    await waitFor(() => expect(host.calls().filter((call) => call[0] === "run").length).toBeGreaterThan(reads));
    await new Promise((resolve) => setTimeout(resolve, 50));
    flush();

    fireEvent.click(await enabled("Save draft"));
    expect(await screen.findByRole("alert")).toHaveTextContent("The draft changed while you were editing");
    fireEvent.click(await enabled("Load the new draft"));
    expect(screen.getByLabelText("outcome/CLAUDE.md")).toHaveValue("Their text.");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();

    // Saving now names the revision the new draft was read at.
    fireEvent.input(screen.getByLabelText("outcome/CLAUDE.md"), "Their text, and mine.");
    fireEvent.click(await enabled("Save draft"));
    await waitFor(() =>
      expect(host.calls()).toContainEqual([
        "save-draft",
        "--item",
        "run-review01",
        "--revision",
        "2",
        "--draft-revision",
        "draft-1",
        JSON.stringify({ "outcome/CLAUDE.md": "Their text, and mine." }),
      ]),
    );
  });

  it("says the review changed and reads the run again when another window changed it first", async () => {
    const host = renderWithFakeHost({ confirm: () => true, openOnReady: "/runs/run-review01", reviewMovedOn: true });
    fireEvent.click(await enabled("Dismiss"));

    expect(await screen.findByRole("alert")).toHaveTextContent("Read the run again and retry.");
    // The page read the run again, so the next action names the new revision.
    fireEvent.click(await enabled("Dismiss"));
    await waitFor(() => expect(host.calls()).toContainEqual(["dismiss", "--item", "run-review01", "--revision", "2"]));
    expect(await screen.findByText(/Review · Dismissed/)).toBeInTheDocument();
  });
});

describe("cancelling a run", () => {
  it("cancels a running run from its page", async () => {
    const host = renderWithFakeHost({ openOnReady: "/runs/run-running1" });
    fireEvent.click(await enabled("Cancel run"));

    await waitFor(() => expect(host.calls()).toContainEqual(["cancel", "--item", "run-running1"]));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Cancel run" })).toBeNull());
  });
});
