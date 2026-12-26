import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import * as fixtures from "../fixtures";
import { renderWithFakeHost } from "../test/connect";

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

const region = (name: string) => screen.getByRole("region", { name });

const head = (group: HTMLElement) => group.querySelector<HTMLButtonElement>(".m-hc-group-head")!;
const titles = (list: HTMLElement) => within(list).getAllByRole("listitem").map((item) => item.querySelector(".m-title")?.textContent);

describe("the Hill climbs list", () => {
  it("groups the hill climbs by chat with only the newest chat open, keeps a group the user opened open across a refresh, and opens a hill climb", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs" });
    const fresh = await screen.findByRole("region", { name: "Untitled chat" });
    expect(screen.getByRole("button", { name: /^Hill climbs/ })).toHaveAttribute("aria-current", "page");
    const asking = screen.getByRole("region", { name: "Make agents reply in Slack and on GitHub the way I would" });
    const done = screen.getByRole("region", { name: "Do past replies help drafts sound like me?" });
    const other = screen.getByRole("region", { name: "Not from a chat · 1" });
    expect([fresh, asking, done, other].map((group) => head(group).getAttribute("aria-expanded"))).toEqual(["true", "false", "false", "false"]);
    expect(within(fresh).getByRole("list", { name: "Hill climbs" })).toHaveTextContent("No hill climb yet.");
    expect(within(done).queryByRole("list", { name: "Hill climbs" })).not.toBeInTheDocument();
    // Each group has its own climb; the list has no climb of every hill climb.
    expect(screen.queryByRole("region", { name: "Climb so far" })).not.toBeInTheDocument();

    fireEvent.click(head(done));
    expect(head(done)).toHaveAttribute("aria-expanded", "true");
    expect(titles(within(done).getByRole("list", { name: "Hill climbs" }))).toEqual([
      "Do past replies help drafts sound like you?",
      "Does a checklist help drafts reach your point?",
      "Do fewer rules keep drafts in your voice?",
    ]);
    expect(within(within(done).getByRole("region", { name: "Climb" })).getAllByRole("button", { name: /Open it$/ })).toHaveLength(3);

    // Prompting Time reports a change and the list is read again: the groups stay as the user left them.
    const before = host.calls().length;
    host.changed(["runs-changed"]);
    await waitFor(() => expect(host.calls().slice(before)).toContainEqual(["chats"]));
    await new Promise((resolve) => setTimeout(resolve, 50));
    flush();
    const again = screen.getByRole("region", { name: "Do past replies help drafts sound like me?" });
    expect(head(again)).toHaveAttribute("aria-expanded", "true");
    expect(head(screen.getByRole("region", { name: "Untitled chat" }))).toHaveAttribute("aria-expanded", "true");
    expect(head(screen.getByRole("region", { name: "Not from a chat · 1" }))).toHaveAttribute("aria-expanded", "false");

    const chat = screen.getByRole("region", { name: "Make agents reply in Slack and on GitHub the way I would" });
    fireEvent.click(head(chat));
    const running = within(chat).getByRole("list", { name: "Hill climbs" });
    expect(titles(running)).toEqual(["Does stating the point first help drafts?", "Do labeled examples help drafts reach your point?"]);
    expect(within(running).getByText("Running")).toBeInTheDocument();
    expect(within(running).getByText("Draft")).toBeInTheDocument();
    const unlinked = screen.getByRole("region", { name: "Not from a chat · 1" });
    fireEvent.click(head(unlinked));
    expect(within(within(unlinked).getByRole("list", { name: "Hill climbs" })).getByText("Failed")).toHaveClass("m-failed");

    fireEvent.click(within(running).getByRole("button", { name: "Does stating the point first help drafts?" }));
    expect(await screen.findByRole("heading", { name: "Does stating the point first help drafts?" })).toBeInTheDocument();
    expect(host.calls()).toContainEqual(["experiment-status", "--item", "exp-0000run1"]);
  });
});

describe("a draft hill climb", () => {
  it("shows its plan and edits it in the saved plan, naming the revision read, then starts it after Prompting Time confirms", async () => {
    const confirm = vi.fn(() => true);
    const host = renderWithFakeHost({ confirm, openOnReady: "/hillclimbs/exp-000draft" });
    await screen.findByRole("heading", { name: "Do labeled examples help drafts reach your point?" });
    expect(host.calls()).toContainEqual(["experiment-plan", "--item", "exp-000draft"]);
    const plan = region("Plan");
    expect(plan).toHaveTextContent("Do labeled examples help drafts reach your point?");
    expect(plan).toHaveTextContent("labeled");
    expect(plan).toHaveTextContent("terse");
    expect(plan).toHaveTextContent("2 judges per item, side by side and blind, on reasoning, wording; reasoning decides");
    expect(plan).toHaveTextContent("the first 2 items run every step first");

    fireEvent.click(within(plan).getByRole("button", { name: "Edit plan" }));
    // Every field has a visible label, the question's included.
    expect(within(plan).getByText("Question", { selector: "label" })).toBeInTheDocument();
    expect(within(plan).getByRole("textbox", { name: "Question" })).toHaveValue("Do labeled examples help drafts reach your point?");
    fireEvent.input(within(plan).getByRole("spinbutton", { name: "Pilot items" }), "3");
    fireEvent.click(within(plan).getByRole("button", { name: "Save plan" }));
    await waitFor(() => expect(host.calls().some((call) => call[0] === "experiment-plan" && call.includes("--revision"))).toBe(true));
    const saved = host.calls().find((call) => call[0] === "experiment-plan" && call.includes("--revision"))!;
    expect(saved.slice(0, 5)).toEqual(["experiment-plan", "--item", "exp-000draft", "--revision", "1"]);
    const written = JSON.parse(saved[5]) as Record<string, unknown>;
    expect(written.pilot_items).toBe(3);
    expect(written.arms).toEqual(fixtures.experimentPlan(fixtures.experimentCards()[1]).arms);
    expect(await within(region("Plan")).findByText(/the first 3 items run every step first/)).toBeInTheDocument();

    fireEvent.click(await enabled(() => screen.getByRole("button", { name: "Start" })));
    await waitFor(() => expect(confirm).toHaveBeenCalledWith("experiment-start", ["--item", "exp-000draft", "--revision", "2"]));
    expect(await screen.findByText("Pilot running")).toBeInTheDocument();
    expect(await screen.findByText("Started the hill climb.")).toBeInTheDocument();
  });

  it("keeps Start off while the plan is being edited, saying why, so starting never drops the edits", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/exp-000draft" });
    await screen.findByRole("heading", { name: "Do labeled examples help drafts reach your point?" });
    const start = await enabled(() => screen.getByRole("button", { name: "Start" }));
    expect(screen.queryByText("Save or discard your edits first")).not.toBeInTheDocument();

    fireEvent.click(within(region("Plan")).getByRole("button", { name: "Edit plan" }));
    fireEvent.input(within(region("Plan")).getByRole("spinbutton", { name: "Pilot items" }), "3");
    expect(start).toBeDisabled();
    expect(start).toHaveAccessibleDescription("Save or discard your edits first");
    expect(screen.getByText("Save or discard your edits first")).toBeVisible();
    fireEvent.click(start);
    expect(host.calls().some(([action]) => action === "experiment-start")).toBe(false);

    fireEvent.click(within(region("Plan")).getByRole("button", { name: "Cancel editing" }));
    expect(screen.queryByText("Save or discard your edits first")).not.toBeInTheDocument();
    expect(await enabled(() => screen.getByRole("button", { name: "Start" }))).not.toHaveAccessibleDescription();
  });

  it("shows the saved plan again when the plan changed since the page read it", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/exp-000draft", planMovedOn: true });
    await screen.findByRole("heading", { name: "Do labeled examples help drafts reach your point?" });
    const reads = () => host.calls().filter(([action]) => action === "experiment-status").length;
    const before = reads();
    fireEvent.click(within(region("Plan")).getByRole("button", { name: "Edit plan" }));
    fireEvent.click(within(region("Plan")).getByRole("button", { name: "Save plan" }));
    expect(await within(region("Plan")).findByRole("alert")).toHaveTextContent("The plan changed since you opened it, so nothing was saved.");
    expect(within(region("Plan")).queryByRole("button", { name: "Save plan" })).not.toBeInTheDocument();
    await waitFor(() => expect(reads()).toBeGreaterThan(before));
  });

  it("refuses to save over a plan the agent saved while the user edited", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/exp-000draft" });
    await screen.findByRole("heading", { name: "Do labeled examples help drafts reach your point?" });
    fireEvent.click(within(region("Plan")).getByRole("button", { name: "Edit plan" }));
    fireEvent.input(within(region("Plan")).getByRole("spinbutton", { name: "Pilot items" }), "3");
    host.agentSavesPlan("exp-000draft", { ...fixtures.experimentPlan(fixtures.experimentCards()[1]), question: "Does a shorter skill help?" });
    await waitFor(() => expect(host.calls().filter(([action]) => action === "experiment-status")).toHaveLength(2));
    await new Promise((resolve) => setTimeout(resolve, 50));
    flush();

    fireEvent.click(within(region("Plan")).getByRole("button", { name: "Save plan" }));
    expect(await within(region("Plan")).findByRole("alert")).toHaveTextContent("The plan changed since you opened it, so nothing was saved.");
    const saved = host.calls().find((call) => call[0] === "experiment-plan" && call.includes("--revision"))!;
    expect(saved.slice(0, 5)).toEqual(["experiment-plan", "--item", "exp-000draft", "--revision", "1"]);
    expect(await within(region("Plan")).findByText("Does a shorter skill help?")).toBeInTheDocument();
  });
});

describe("a hill climb or chat the page can't read", () => {
  it("says why, with the way back to the list", async () => {
    renderWithFakeHost({ openOnReady: "/hillclimbs/exp-gone0001" });
    expect(await screen.findByRole("alert")).toHaveTextContent("There is no experiment exp-gone0001.");
    fireEvent.click(screen.getByRole("button", { name: "Back to hill climbs" }));
    expect(await screen.findByRole("heading", { name: "Hill climbs" })).toBeInTheDocument();
  });
});

describe("a running hill climb", () => {
  it("shows its counts, folds its pinned plan to one line, and opens its log on click", async () => {
    renderWithFakeHost({ openOnReady: "/hillclimbs/exp-0000run1" });
    await screen.findByRole("heading", { name: "Does stating the point first help drafts?" });
    expect(within(region("Plan")).getByRole("button", { name: /Plan · labeled, terse vs base · dev split · 2 steps/ })).toHaveAttribute("aria-expanded", "false");

    const progress = region("Progress");
    expect(within(progress).getByRole("status")).toHaveTextContent("Full run · 10 of 24 calls succeeded · 1 failed");
    expect(within(progress).getByText("1 failed")).toHaveClass("m-failed");
    expect(within(progress).getByRole("progressbar", { name: "Calls finished" })).toHaveAttribute("aria-valuenow", "11");
    expect(screen.getByRole("button", { name: "Cancel" })).toBeInTheDocument();

    const log = within(progress).getByRole("button", { name: /Log · 4 messages/ });
    expect(log).toHaveAttribute("aria-expanded", "false");
    expect(within(progress).queryByRole("list", { name: "Log" })).not.toBeInTheDocument();
    fireEvent.click(log);
    expect(log).toHaveAttribute("aria-expanded", "true");
    const events = within(progress).getByRole("list", { name: "Log" });
    expect(within(events).getByText("Full run: 6 more items")).toBeInTheDocument();
    expect(within(events).getByText(/draft terse i05 failed/)).toHaveClass("m-failed");
  });
});

describe("a finished hill climb", () => {
  it("shows the verdict first, each arm's interval, and installs the accepted arm after Prompting Time confirms", async () => {
    const confirm = vi.fn(() => true);
    renderWithFakeHost({ confirm, openOnReady: "/hillclimbs/exp-0000done" });
    await screen.findByRole("heading", { name: "Do past replies help drafts sound like you?" });
    expect(within(region("Progress")).getByRole("button", { name: /Progress · 72 of 72 calls succeeded, 0 failed/ })).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Suggestions" })).not.toBeInTheDocument();

    const result = await screen.findByRole("region", { name: "Result" });
    expect(result.querySelector(".m-hc-verdict")).toHaveTextContent("labeled vs base: +0.22 (95% range +0.05 to +0.40), beats base");
    const arms = within(result).getByRole("list", { name: "Each arm against base" });
    const [labeled, terse] = within(arms).getAllByRole("listitem");
    expect(labeled).toHaveTextContent("labeled+0.22 (+0.05 to +0.40) beats base · accepted");
    expect(within(labeled).getByText(/beats base/)).toHaveClass("m-good");
    expect(terse).toHaveTextContent("terse−0.05 (−0.20 to +0.10) within noise");
    expect(within(result).getByText(/By source, a rough look: github: labeled \+0\.30 \(n=6\)/)).toBeInTheDocument();
    expect(within(result).getByRole("button", { name: /Most disagreed items · 2/ })).toBeInTheDocument();

    const skill = within(result).getByRole("textbox", { name: "Skill name" });
    expect(skill).toHaveValue("matt-voice");
    expect(within(result).getByRole("textbox", { name: "Backup label" })).toHaveValue("labeled");
    // A name skill-install refuses turns Install off and says why under the field.
    fireEvent.input(skill, "matt voice");
    expect(within(result).getByRole("button", { name: "Install" })).toBeDisabled();
    expect(skill).toHaveAccessibleDescription(/Use letters, digits, and \. _ - only/);
    fireEvent.input(skill, "matt-voice");
    expect(skill).not.toHaveAttribute("aria-invalid");
    fireEvent.click(within(result).getByRole("button", { name: "Install" }));
    await waitFor(() =>
      expect(confirm).toHaveBeenCalledWith("skill-install", ["--item", "exp-0000done", "--arm", "labeled", "--name", "matt-voice", "--label", "labeled"]),
    );
    expect(await within(region("Result")).findByText("Installed")).toHaveClass("m-good");
    expect(within(region("Result")).getByText("/Users/me/.claude/skill-backups/2026-12-04-before-labeled/matt-voice")).toBeInTheDocument();
    expect(
      within(region("Result")).getByText(
        "rm -rf '/Users/me/.claude/skills/matt-voice' && cp -R '/Users/me/.claude/skill-backups/2026-12-04-before-labeled/matt-voice' '/Users/me/.claude/skills/matt-voice'",
      ),
    ).toBeInTheDocument();
  });

  it("names its sections one level under its title, on its own page and in the chat's panel, with the whole title in the h1's tooltip", async () => {
    const levels = (within: HTMLElement) => [...within.querySelectorAll("h1, h2, h3, h4, h5, h6")].map((heading) => `${heading.tagName} ${heading.textContent}`);
    renderWithFakeHost({ openOnReady: "/hillclimbs/exp-0000done" });
    const title = await screen.findByRole("heading", { level: 1, name: "Do past replies help drafts sound like you?" });
    // The header cuts a long title to two lines; its tooltip holds the whole of it.
    expect(title).toHaveAttribute("title", "Do past replies help drafts sound like you?");
    const page = title.closest("article")!;
    await within(page).findByRole("heading", { level: 2, name: "Result" });
    expect(within(page).getByRole("heading", { level: 3, name: "Install" })).toBeInTheDocument();
    // No level is skipped under the h1.
    const order = levels(page).map((line) => Number(line[1]));
    order.forEach((level, at) => expect(level - (order[at - 1] ?? 1)).toBeLessThanOrEqual(1));
  });

  it("shows the suggestions waiting on the user", async () => {
    renderWithFakeHost({
      openOnReady: "/hillclimbs/exp-0000done",
      experimentDetail: (card) => ({ ...fixtures.experiment(card), suggestions: [{ kind: "drop_answer_key", message: "Leave out i04: its answer key looks wrong." }] }),
    });
    const suggestions = await screen.findByRole("region", { name: "Suggestions" });
    expect(within(suggestions).getByText("Waiting on you")).toHaveClass("m-warning");
    expect(suggestions).toHaveTextContent("Suggestions · 1");
    expect(suggestions).toHaveTextContent("Leave out i04: its answer key looks wrong. · drop answer key");
  });
});
