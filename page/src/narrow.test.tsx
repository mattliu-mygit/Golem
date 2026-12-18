import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithFakeHost } from "./test/connect";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const click = (element: Element) => (dom.click(element), flush());

/** The width the page's own folds measure, as Prompting Time's plugin pane in a small window. */
let width = 420;
const FOLDS = [".m-page", ".m-hc-railed"];
// jsdom lays nothing out; this observer reports `width` for the elements whose folds follow it.
class SizedObserver {
  constructor(private readonly report: ResizeObserverCallback) {}
  observe(element: Element) {
    if (FOLDS.some((selector) => element.matches(selector))) queueMicrotask(() => (this.report([{ contentRect: { width } } as ResizeObserverEntry], this as unknown as ResizeObserver), flush()));
  }
  unobserve() {}
  disconnect() {}
}

beforeEach(() => vi.stubGlobal("ResizeObserver", SizedObserver));
afterEach(() => {
  vi.unstubAllGlobals();
  width = 420;
});

describe("a narrow page", () => {
  it("folds the sidebar to its rail though the user left it open, and a tab picked from it folds it again", async () => {
    renderWithFakeHost({ openOnReady: "/settings" });
    expect(await screen.findByRole("heading", { name: "Settings" })).toBeInTheDocument();
    const sidebar = screen.getByRole("navigation", { name: "Golem", hidden: true });
    await waitFor(() => expect(sidebar).not.toBeVisible());
    // The choice the user made in a wide window stays.
    expect(globalThis.localStorage.getItem("golem.sidebar")).toBeNull();

    click(screen.getByRole("button", { name: /^Golem/ }));
    expect(sidebar).toBeVisible();
    // Picked from the keyboard, so the focus leaves with the sidebar for its rail.
    const providers = within(sidebar).getByRole("button", { name: /^Providers/ });
    providers.focus();
    click(providers);
    expect(await screen.findByRole("heading", { name: "Providers" })).toBeInTheDocument();
    expect(sidebar).not.toBeVisible();
    expect(screen.getByRole("button", { name: /^Golem/ })).toHaveFocus();
  });

  it("keeps the sidebar open in a wide page", async () => {
    width = 1200;
    renderWithFakeHost({ openOnReady: "/settings" });
    expect(await screen.findByRole("heading", { name: "Settings" })).toBeInTheDocument();
    await Promise.resolve();
    flush();
    expect(screen.getByRole("navigation", { name: "Golem" })).toBeVisible();
  });

  it("folds the chat's experiment panel, which opened covers the chat until Fold", async () => {
    renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    const chat = await screen.findByRole("region", { name: "Chat" });
    const panel = document.querySelector<HTMLElement>("aside.m-hc-panel")!;
    await waitFor(() => expect(panel).not.toBeVisible());
    const railed = document.querySelector(".m-hc-railed")!;
    expect(railed).toHaveAttribute("data-panel", "folded");

    click(await screen.findByRole("button", { name: /^Experiment · Running · Does stating the point first help drafts\?/ }));
    expect(panel).toBeVisible();
    // app.css hides the chat while the panel covers it.
    expect(railed).toHaveAttribute("data-panel", "cover");
    expect(globalThis.localStorage.getItem("golem.hillclimb.experiment-panel")).toBeNull();

    click(within(panel).getByRole("button", { name: /Fold/ }));
    expect(railed).toHaveAttribute("data-panel", "folded");
    expect(chat).toBeVisible();
  });
});
