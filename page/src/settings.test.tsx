import { fireEvent as dom, screen } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { renderWithFakeHost } from "./test/connect";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
  input: (element: Element, value: string) => (dom.input(element, { target: { value } }), flush()),
};

const search = (query: string) => fireEvent.input(screen.getByRole("searchbox", { name: "Search settings" }), query);

// The seven settings of schemas/plugin-settings.json, by title.
const TITLES = ["Run database", "Sandbox runtime", "OpenTelemetry export", "OpenTelemetry prompts and answers", "Chat agent", "Chat agent model", "Chat agent command"];
const shown = () => TITLES.filter((title) => screen.queryByLabelText(title) !== null);

describe("searching the Settings tab", () => {
  it("searching chat finds the chat harness settings", async () => {
    renderWithFakeHost({ openOnReady: "/settings" });
    await screen.findByRole("textbox", { name: "Run database" });
    search("chat harness");
    expect(shown()).toEqual(["Chat agent", "Chat agent model", "Chat agent command"]);
    expect(screen.getByText("3 of 7 settings")).toBeInTheDocument();
  });

  it("an edit hidden by the search is still saved", async () => {
    const host = renderWithFakeHost({ openOnReady: "/settings" });
    await screen.findByRole("textbox", { name: "Run database" });
    search("chat agent model");
    fireEvent.input(screen.getByRole("textbox", { name: "Chat agent model" }), "gemini-4-neon");
    search("otel");
    expect(screen.queryByLabelText("Chat agent model")).not.toBeInTheDocument();
    expect(screen.getByText("1 changed setting is hidden by the search.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Saved.")).toBeInTheDocument();
    expect(host.calls()).toContainEqual(["save-settings", '{"chat_harness_model":"gemini-4-neon"}']);
  });

  it("a refusal for a field the search hides shows its reason and Show reveals the field", async () => {
    renderWithFakeHost({ openOnReady: "/settings" });
    await screen.findByRole("textbox", { name: "Run database" });
    search("sandbox");
    fireEvent.input(screen.getByRole("textbox", { name: "Sandbox runtime" }), "/no/such/runtime.json");
    search("chat agent model");
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("Sandbox runtime: sandbox_runtime names /no/such/runtime.json, which is not a file")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Show" }));
    expect(screen.getByRole("searchbox", { name: "Search settings" })).toHaveValue("");
    expect(screen.getByRole("textbox", { name: "Sandbox runtime" })).toHaveFocus();
    expect(screen.queryByRole("button", { name: "Show" })).not.toBeInTheDocument();
  });

  it("no match offers Clear", async () => {
    renderWithFakeHost({ openOnReady: "/settings" });
    await screen.findByRole("textbox", { name: "Run database" });
    search("zzz");
    expect(shown()).toEqual([]);
    expect(screen.getByText("No settings match “zzz”.", { exact: false })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Clear" }));
    expect(shown()).toEqual(TITLES);
    expect(screen.getByRole("searchbox", { name: "Search settings" })).toHaveValue("");
  });
});
