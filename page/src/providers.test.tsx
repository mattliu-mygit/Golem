import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { CODEX_WARNING } from "./Providers";
import { renderWithFakeHost } from "./test/connect";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
  input: (element: Element, value: string) => (dom.input(element, { target: { value } }), flush()),
};

// After an action, the page holds the action buttons disabled for HOLD_MS, so a test waits for the
// next button it presses to be enabled.
const enabled = (find: () => HTMLElement) =>
  waitFor(
    () => {
      const button = find();
      expect(button).toBeEnabled();
      return button;
    },
    { timeout: 2_000 },
  );

describe("provider sign-in", () => {
  it("warns before Codex's sign-in starts, and starts it only from the warning", async () => {
    const confirm = vi.fn(() => true);
    const host = renderWithFakeHost({ confirm, openOnReady: "/providers", holdSignIn: true });
    fireEvent.click(await screen.findByRole("button", { name: "Check providers" }));
    const codex = (await screen.findByText("Codex")).closest("li")!;
    fireEvent.click(await enabled(() => within(codex).getByRole("button", { name: "Sign in" })));

    const warning = screen.getByRole("dialog", { name: "Sign in to Codex" });
    expect(within(warning).getByText(CODEX_WARNING)).toBeInTheDocument();
    expect(CODEX_WARNING).toBe("Starting sign-in removes the current Codex login, even if you cancel.");
    expect(host.calls().some(([action]) => action === "sign-in")).toBe(false);

    fireEvent.click(await enabled(() => within(warning).getByRole("button", { name: "Start sign-in" })));
    await waitFor(() => expect(confirm).toHaveBeenCalledWith("sign-in", ["--item", "codex"]));

    // While the browser sign-in waits: the fallback link and a field for a pasted code. The other
    // buttons stay usable; only Sign in waits.
    const panel = await screen.findByRole("dialog", { name: "Signing in with codex login" });
    expect(screen.getByRole("button", { name: "Check providers" })).toBeEnabled();
    expect(within(codex).getByRole("button", { name: "Sign in" })).toBeDisabled();
    expect(await within(panel).findByText("https://codex.example/sign-in")).toBeInTheDocument();
    fireEvent.input(within(panel).getByLabelText("Code from the browser, if it shows one"), "abc123");
    fireEvent.click(within(panel).getByRole("button", { name: "Submit code" }));
    await waitFor(() => expect(host.codes).toEqual(["abc123"]));

    host.finishSignIn();
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(within(screen.getByText("Codex").closest("li")!).getByText("Signed in")).toBeInTheDocument();
  });

  it("signs in to Codex with a device code, showing the link and the code", async () => {
    const confirm = vi.fn(() => true);
    const host = renderWithFakeHost({ confirm, openOnReady: "/providers", holdSignIn: true });
    fireEvent.click(await screen.findByRole("button", { name: "Check providers" }));
    const codex = (await screen.findByText("Codex")).closest("li")!;
    fireEvent.click(await enabled(() => within(codex).getByRole("button", { name: "Sign in" })));

    const warning = screen.getByRole("dialog", { name: "Sign in to Codex" });
    expect(within(warning).getByText(CODEX_WARNING)).toBeInTheDocument();
    fireEvent.click(await enabled(() => within(warning).getByRole("button", { name: "Use a device code" })));
    await waitFor(() => expect(confirm).toHaveBeenCalledWith("sign-in", ["--item", "codex", "--device-auth"]));

    const panel = await screen.findByRole("dialog", { name: "Signing in with codex login --device-auth" });
    expect(await within(panel).findByText("BUT6-0M8K4")).toBeInTheDocument();
    expect(within(panel).getByText("https://auth.openai.com/codex/device")).toBeInTheDocument();
    expect(within(panel).queryByLabelText("Code from the browser, if it shows one")).not.toBeInTheDocument();
    host.finishSignIn();
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });
});

describe("an outdated CLI", () => {
  it("shows eevee's message, counts as blocking, and offers no sign-in", async () => {
    const message = "`devin` is version 3000.11.1, older than 3000.11.234, the oldest eevee runs: update devin";
    renderWithFakeHost({
      openOnReady: "/providers",
      providerCheck: () => ({
        format: 1,
        checked_at: "2026-11-26T18:00:00+00:00",
        providers: [
          { id: "claude", title: "Claude", state: "signed_in", detail: null },
          { id: "codex", title: "Codex", state: "signed_out", detail: "Not logged in" },
          { id: "devin", title: "Devin", state: "outdated", detail: message },
        ],
      }),
    });
    fireEvent.click(await screen.findByRole("button", { name: "Check providers" }));
    const devin = (await screen.findByText("Devin")).closest("li")!;
    expect(within(devin).getByText("Needs an update")).toBeInTheDocument();
    expect(within(devin).getByText(message)).toBeInTheDocument();
    expect(within(devin).queryByRole("button", { name: "Sign in" })).not.toBeInTheDocument();
    expect(await screen.findByRole("button", { name: /^Providers\s*1 signed out, 1 outdated$/ })).toBeInTheDocument();
  });
});
