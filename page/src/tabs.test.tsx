import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { renderWithFakeHost } from "./test/connect";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
  input: (element: Element, value: string) => (dom.input(element, { target: { value } }), flush()),
};

const tab = (name: RegExp) => screen.getByRole("button", { name });

describe("Golem's tab sidebar", () => {
  it("starts on Hill climbs, counts signed-out providers, and opens each tab's route", async () => {
    const host = renderWithFakeHost();
    // The hill climbs are read once Prompting Time opened /, before the user picks a tab.
    await waitFor(() => expect(host.calls()).toContainEqual(["experiments"]));
    const sidebar = screen.getByRole("navigation", { name: "Golem" });
    expect(within(sidebar).getByRole("button", { name: /^Hill climbs/ })).toHaveAttribute("aria-current", "page");
    expect(within(sidebar).getAllByRole("button").map((button) => button.textContent)).toEqual(["Hill climbs", "Providers", "Settings"]);

    fireEvent.click(tab(/^Providers/));
    fireEvent.click(await screen.findByRole("button", { name: "Check providers" }));
    // Codex is signed out; Cursor isn't installed, which isn't counted.
    expect(await within(sidebar).findByRole("button", { name: /^Providers\s*1 signed out$/ })).toHaveAttribute("aria-current", "page");

    fireEvent.click(tab(/^Settings/));
    expect(await screen.findByRole("heading", { name: "Settings" })).toBeInTheDocument();
    fireEvent.click(tab(/^Hill climbs/));
    expect(await screen.findByRole("heading", { name: "Hill climbs" })).toBeInTheDocument();
  });

  it("selects the tab Prompting Time opens", async () => {
    const host = renderWithFakeHost({ openOnReady: "/settings" });
    expect(await screen.findByRole("heading", { name: "Settings" })).toBeInTheDocument();
    expect(tab(/^Settings/)).toHaveAttribute("aria-current", "page");
    host.open("/providers");
    await waitFor(() => expect(tab(/^Providers/)).toHaveAttribute("aria-current", "page"));
    expect(screen.getByRole("heading", { name: "Providers" })).toBeInTheDocument();
  });

  it("folds to a rail that says what waits on you, opens again by click or ⌘B, and keeps the choice", async () => {
    renderWithFakeHost({ openOnReady: "/providers" });
    fireEvent.click(await screen.findByRole("button", { name: "Check providers" }));
    await screen.findByText("Codex");
    const sidebar = screen.getByRole("navigation", { name: "Golem" });
    const fold = screen.getByRole("button", { name: "Fold the sidebar" });
    fold.focus();
    fireEvent.click(fold);
    expect(sidebar).not.toBeVisible();
    const rail = await screen.findByRole("button", { name: "Golem · 1 signed out" });
    expect(rail).toHaveFocus();
    expect(globalThis.localStorage.getItem("golem.sidebar")).toBe("0");

    fireEvent.click(rail);
    expect(sidebar).toBeVisible();
    expect(fold).toHaveFocus();
    dom.keyDown(document.body, { key: "b", metaKey: true });
    flush();
    expect(sidebar).not.toBeVisible();
    dom.keyDown(document.body, { key: "b", ctrlKey: true });
    flush();
    expect(sidebar).toBeVisible();
  });

  it("opens folded when the user folded it last", async () => {
    globalThis.localStorage.setItem("golem.sidebar", "0");
    renderWithFakeHost({ openOnReady: "/settings" });
    expect(await screen.findByRole("heading", { name: "Settings" })).toBeInTheDocument();
    expect(document.querySelector("nav[aria-label=Golem]")).not.toBeVisible();
    expect(screen.getByRole("button", { name: /^Golem/ })).toBeVisible();
  });
});

describe("the Settings tab", () => {
  it("shows get-settings in the schema's fields and saves only the changed ones with save-settings", async () => {
    const host = renderWithFakeHost({ openOnReady: "/settings" });
    const runtime = await screen.findByRole("textbox", { name: "Sandbox runtime" });
    expect(runtime).toHaveValue("/Users/me/smol-runtime.json");
    expect(tab(/^Settings/)).toHaveAttribute("aria-current", "page");

    fireEvent.input(screen.getByRole("textbox", { name: "Run database" }), "/Users/me/runs.db");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText(/restart Golem in Prompting Time/)).toBeInTheDocument();
    expect(host.calls()).toContainEqual(["save-settings", '{"run_db":"/Users/me/runs.db"}']);
    expect(screen.getByRole("textbox", { name: "Run database" })).toHaveValue("/Users/me/runs.db");
  });

  it("chooses the chat agent from a list and a custom agent's command one word per line, which the next new chat uses without a restart", async () => {
    const host = renderWithFakeHost({ openOnReady: "/settings" });
    const agent = await screen.findByRole("combobox", { name: "Chat agent" });
    expect([...agent.querySelectorAll("option")].map((option) => option.value)).toEqual(expect.arrayContaining(["devin", "claude", "codex", "custom"]));
    (agent as HTMLSelectElement).value = "custom";
    agent.dispatchEvent(new Event("change", { bubbles: true }));
    fireEvent.input(screen.getByRole("textbox", { name: "Chat agent command" }), "my-agent\n--acp\n");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved.")).toBeInTheDocument();
    expect(host.calls()).toContainEqual(["save-settings", '{"chat_harness":"custom","chat_harness_command":["my-agent","--acp"]}']);
  });

  it("shows the chat agent get-settings prints, the schema's default when none is saved, and saves only what changed", async () => {
    const host = renderWithFakeHost({ openOnReady: "/settings" });
    const agent = (await screen.findByRole("combobox", { name: "Chat agent" })) as HTMLSelectElement;
    expect(agent.value).toBe("devin");
    expect([...agent.options].map((option) => option.value)).toEqual(["devin", "claude", "codex", "cursor", "custom"]);
    const level = screen.getByRole("combobox", { name: "Chat agent permissions" }) as HTMLSelectElement;
    expect(level.value).toBe("full");
    fireEvent.input(screen.getByRole("textbox", { name: "Chat agent model" }), "gemini-4-neon");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved.")).toBeInTheDocument();
    expect(host.calls()).toContainEqual(["save-settings", '{"chat_harness_model":"gemini-4-neon"}']);
    expect(agent.value).toBe("devin");
  });

  it("shows a saved chat agent", async () => {
    renderWithFakeHost({ openOnReady: "/settings", settings: { chat_harness: "claude" } });
    const agent = (await screen.findByRole("combobox", { name: "Chat agent" })) as HTMLSelectElement;
    expect(agent.value).toBe("claude");
  });

  it("shows Golem's refusal under the field it names", async () => {
    renderWithFakeHost({ openOnReady: "/settings" });
    const runtime = await screen.findByRole("textbox", { name: "Sandbox runtime" });
    fireEvent.input(runtime, "/no/such/runtime.json");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(runtime).toHaveAccessibleDescription(/sandbox_runtime names \/no\/such\/runtime.json, which is not a file/));
    expect(runtime).toHaveAttribute("aria-invalid", "true");
    expect(screen.queryByText("Saved.")).not.toBeInTheDocument();
  });
});
