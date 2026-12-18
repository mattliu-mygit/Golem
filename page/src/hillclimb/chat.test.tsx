import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import * as fixtures from "../fixtures";
import type { ExperimentCard } from "../shared/types";
import { renderWithFakeHost } from "../test/connect";
import type { ChatItem } from "./chatTypes";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
  input: (element: Element, value: string) => (dom.input(element, { target: { value } }), flush()),
};

const ASKED = "Run bin/golem experiment-start --item exp-0000run1";

const head = (group: HTMLElement) => group.querySelector<HTMLButtonElement>(".m-hc-group-head")!;

describe("the Hill climbs list's chats", () => {
  it("heads each chat's group with its agent, status, count, and newest hill climb's status and verdict, and New chat starts one and opens it", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs" });
    const fresh = await screen.findByRole("region", { name: "Untitled chat" });
    const asking = screen.getByRole("region", { name: "Make agents reply in Slack and on GitHub the way I would" });
    const done = screen.getByRole("region", { name: "Do past replies help drafts sound like me?" });
    const other = screen.getByRole("region", { name: "Not from a chat · 1" });
    // Newest chat first, and the hill climbs no chat made last.
    expect([...document.querySelectorAll(".m-hc-group")]).toEqual([fresh, asking, done, other]);
    expect(head(fresh)).toHaveTextContent("No hill climb yet");
    expect(head(fresh)).toHaveTextContent("0 experiments");
    expect(within(head(asking)).getByText("Needs you")).toHaveClass("m-warning");
    expect(head(asking)).toHaveTextContent("Devin");
    expect(head(asking)).toHaveTextContent("Running");
    expect(head(asking)).toHaveTextContent("2 experiments");
    expect(within(head(done)).getByText(/labeled vs base: \+0\.22/)).toBeInTheDocument();
    expect(head(done)).toHaveTextContent("Claude");
    expect(head(done)).toHaveTextContent("Done");
    expect(head(done)).toHaveTextContent("3 experiments");
    expect(within(head(other)).getByText("Failed")).toHaveClass("m-failed");
    // The one primary action stays New chat; a group opens its chat with a plain button.
    expect(within(fresh).getByRole("button", { name: "Open chat" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "New chat" }));
    expect(await screen.findByRole("heading", { name: "Untitled chat" })).toBeInTheDocument();
    expect(host.calls()).toContainEqual(["chat-new"]);
    expect(host.calls()).toContainEqual(["chat-read", "--item", "chat-new3"]);
    expect(screen.getByText("What do you want agents to do better?")).toBeInTheDocument();
    expect(screen.getByText("No experiment yet; the agent will plan one")).toBeInTheDocument();
  });
});

describe("a chat", () => {
  it("deletes from its ⋯ menu through Prompting Time's confirmation, goes to the list, and keeps its hill climbs", async () => {
    const confirm = vi.fn(() => true);
    const host = renderWithFakeHost({ confirm, openOnReady: "/hillclimbs/chat/chat-000ask1" });
    fireEvent.click(await screen.findByRole("button", { name: "More actions for chat-000ask1" }));
    // Delete comes last, away from Back to hill climbs.
    await screen.findByRole("menuitem", { name: /^Delete chat/ });
    const items = screen.getByRole("menu").querySelectorAll("[role^=menuitem]");
    expect(items[items.length - 1]).toHaveAccessibleName(/^Delete chat/);
    fireEvent.click(screen.getByRole("menuitem", { name: /^Delete chat/ }));
    await waitFor(() => expect(confirm).toHaveBeenCalledWith("chat-delete", ["--item", "chat-000ask1"]));
    // The page passes only the item; Prompting Time adds --print and --expect.
    expect(host.calls()).toContainEqual(["chat-delete", "--item", "chat-000ask1"]);
    expect(await screen.findByRole("heading", { name: "Hill climbs" })).toBeInTheDocument();
    expect(await screen.findByRole("region", { name: "Not from a chat · 3" })).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Make agents reply in Slack and on GitHub the way I would" })).not.toBeInTheDocument();
  });

  it("stays on the chat, saying nothing, when the delete's confirmation is cancelled", async () => {
    const host = renderWithFakeHost({ confirm: () => false, openOnReady: "/hillclimbs/chat/chat-000ask1" });
    fireEvent.click(await screen.findByRole("button", { name: "More actions for chat-000ask1" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: /^Delete chat/ }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-delete", "--item", "chat-000ask1"]));
    expect(screen.getByRole("heading", { name: "Make agents reply in Slack and on GitHub the way I would" })).toBeInTheDocument();
    expect(screen.queryByText("Not deleted:")).not.toBeInTheDocument();
  });

  it("shows the user's and the agent's messages and each tool call with its status, beside the chat's newest hill climb", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    const log = await screen.findByRole("log", { name: "Conversation" });
    expect(screen.getByRole("heading", { name: "Make agents reply in Slack and on GitHub the way I would" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^Hill climbs/ })).toHaveAttribute("aria-current", "page");
    expect(within(log).getByRole("article", { name: "Your message" })).toHaveTextContent("Make agents reply in Slack and on GitHub the way I would");
    expect(within(log).getByRole("article", { name: "Assistant message" })).toHaveTextContent("I found 2,410 past situations where you replied");

    const [made, read] = within(log).getAllByRole("list", { name: "Devin step" });
    expect(within(made).getByText("bin/golem experiment-new")).toBeInTheDocument();
    expect(within(made).getByText("Done")).toBeInTheDocument();
    expect(within(read).getByText("Read ~/notes/voice-corpus/answers")).toBeInTheDocument();
    expect(within(read).getByText("Failed")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "1 request waiting" }));
    expect(document.activeElement).toHaveTextContent("Allow once");

    // The whole climb sits above the newest of the chat's two hill climbs.
    expect(await screen.findByRole("region", { name: "Climb" })).toHaveTextContent("Climb · 2 experiments");
    // The newest of the chat's two hill climbs, as its own page shows it.
    const climb = screen.getByRole("article", { name: "Hill climb" });
    expect(within(climb).getByRole("heading", { name: "Does stating the point first help drafts?" })).toBeInTheDocument();
    expect(within(climb).getByRole("region", { name: "Progress" })).toHaveTextContent("Full run · 10 of 24 calls succeeded · 1 failed");
    expect(host.calls()).toContainEqual(["experiment-status", "--item", "exp-0000run1"]);
    expect(host.calls()).not.toContainEqual(["experiment-status", "--item", "exp-000draft"]);
  });

  it("leaves ACP's catch-all tool kind \"other\" off a step, and shows a real kind", async () => {
    renderWithFakeHost({
      openOnReady: "/hillclimbs/chat/chat-000ask1",
      chatItems: { "chat-000ask1": (items) => [...items, { seq: 99, at: "2026-12-04T18:40:00+00:00", kind: "tool", tool_call_id: "call-9", title: "Read shell", tool_kind: "other", status: "failed" }] },
    });
    const log = await screen.findByRole("log", { name: "Conversation" });
    const steps = within(log).getAllByRole("list", { name: "Devin step" });
    expect(steps.at(-1)).toHaveTextContent("Read shell");
    expect(within(steps.at(-1)!).queryByText("other")).not.toBeInTheDocument();
    expect(within(steps[0]).getByText("execute")).toBeInTheDocument();
  });

  it("shows a failure the chat recorded", async () => {
    renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000done" });
    const log = await screen.findByRole("log", { name: "Conversation" });
    expect(within(log).getByRole("alert")).toHaveTextContent("claude-code-acp exited with status 1");
    expect(await screen.findByRole("article", { name: "Hill climb" })).toHaveTextContent("labeled vs base: +0.22");
  });

  it("shows the chat and its updates when the hill climb beside it can't be read, and the panel says why", async () => {
    let failing = false;
    let added: ChatItem[] = [];
    const host = renderWithFakeHost({
      openOnReady: "/hillclimbs/chat/chat-000ask1",
      chatItems: { "chat-000ask1": (items) => [...items, ...added] },
      wait: (action) => (failing && action === "experiment-status" ? Promise.reject(new Error("The run database is busy.")) : undefined),
    });
    const climb = await screen.findByRole("article", { name: "Hill climb" });
    expect(within(climb).getByRole("heading", { name: "Does stating the point first help drafts?" })).toBeInTheDocument();

    // The agent writes while the hill climb can't be read: the chat shows the new message, and the
    // panel says why it couldn't read the hill climb.
    failing = true;
    added = [{ seq: 99, at: "2026-12-04T18:40:00+00:00", kind: "agent", text: "The second hill climb is planned." }];
    host.changed(["runs-changed"]);
    const log = screen.getByRole("log", { name: "Conversation" });
    expect(await within(log).findByText("The second hill climb is planned.")).toBeInTheDocument();
    const panel = screen.getByRole("complementary", { name: "Experiment" });
    expect(await within(panel).findByRole("alert")).toHaveTextContent("The run database is busy.");

    // The next read that works clears it.
    failing = false;
    host.changed(["runs-changed"]);
    await waitFor(() => expect(within(panel).queryByRole("alert")).not.toBeInTheDocument());
  });

  it("shows a chat whose hill climb can't be read at all, with the panel's error in place of it", async () => {
    renderWithFakeHost({
      openOnReady: "/hillclimbs/chat/chat-000ask1",
      wait: (action) => (action === "experiment-status" ? Promise.reject(new Error("The run database is busy.")) : undefined),
    });
    const log = await screen.findByRole("log", { name: "Conversation" });
    expect(within(log).getByRole("article", { name: "Your message" })).toBeInTheDocument();
    const panel = screen.getByRole("complementary", { name: "Experiment" });
    expect(await within(panel).findByRole("alert")).toHaveTextContent("The run database is busy.");
    expect(within(panel).queryByText("Reading the hill climb…")).not.toBeInTheDocument();
  });

  it("picks a past hill climb from its list or the climb chart, shows it below, and keeps it picked across a refresh", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000done" });
    const climb = await screen.findByRole("region", { name: "Climb" });
    expect(climb).toHaveTextContent("Climb · 3 experiments");
    const picker = within(climb).getByRole("list", { name: "Experiments" });
    const picks = () => within(picker).getAllByRole("button");
    // Newest first, each with its number, status, and verdict in words; the newest is shown first.
    expect(picks().map((pick) => pick.getAttribute("aria-label"))).toEqual([
      "3. Do past replies help drafts sound like you?: Done, labeled +0.22 · beats base",
      "2. Does a checklist help drafts reach your point?: Done, checklist +0.11 · within noise",
      "1. Do fewer rules keep drafts in your voice?: Done, fewer −0.38 · worse than base",
    ]);
    expect(picks().map((pick) => pick.getAttribute("aria-pressed"))).toEqual(["true", "false", "false"]);
    expect(await screen.findByRole("heading", { name: "Do past replies help drafts sound like you?" })).toBeInTheDocument();
    // Each row's swatch has its mark's color on the chart.
    const marks = within(climb).getAllByRole("button", { name: /Show it below$/ });
    expect(marks.map((mark) => mark.querySelector("circle")?.classList.contains("m-climb-c0"))).toEqual([true, false, false]);
    expect(picks()[2].querySelector(".m-climb-swatch")).toHaveClass("m-climb-c0");
    expect(picks()[0].querySelector(".m-climb-swatch")).toHaveClass("m-climb-c2");

    fireEvent.click(picks()[1]);
    expect(await screen.findByRole("heading", { name: "Does a checklist help drafts reach your point?" })).toBeInTheDocument();
    expect(host.calls()).toContainEqual(["experiment-status", "--item", "exp-00noise1"]);
    expect(picks().map((pick) => pick.getAttribute("aria-pressed"))).toEqual(["false", "true", "false"]);

    // The agent writes and the chat is read again: the pick stays, and only it is read.
    const before = host.calls().length;
    host.changed(["runs-changed"]);
    await waitFor(() => expect(host.calls().slice(before)).toContainEqual(["experiment-status", "--item", "exp-00noise1"]));
    await new Promise((resolve) => setTimeout(resolve, 50));
    flush();
    expect(host.calls().slice(before)).not.toContainEqual(["experiment-status", "--item", "exp-0000done"]);
    expect(screen.getByRole("article", { name: "Hill climb" })).toHaveTextContent("Does a checklist help drafts reach your point?");
    expect(picks()[1]).toHaveAttribute("aria-pressed", "true");

    // A click on a mark of the climb chart picks it too, and the chat stays open.
    fireEvent.click(within(screen.getByRole("region", { name: "Climb" })).getAllByRole("button", { name: /Show it below$/ })[0]);
    expect(await screen.findByRole("heading", { name: "Do fewer rules keep drafts in your voice?" })).toBeInTheDocument();
    expect(screen.getByRole("log", { name: "Conversation" })).toBeInTheDocument();
    expect(within(screen.getByRole("region", { name: "Climb" })).getAllByRole("button", { name: /Show it below$/ })[0]).toHaveAttribute("aria-pressed", "true");
  });

  it("answers a permission request with the option chosen, then stops the agent's turn", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    const card = await screen.findByRole("article", { name: ASKED });
    expect(within(card).getByRole("button", { name: "Always allow" })).toBeInTheDocument();
    expect(within(card).getByRole("button", { name: "Reject" })).toBeInTheDocument();
    // Stop shows while the agent waits on the request too.
    expect(screen.getByRole("button", { name: "Stop" })).toBeInTheDocument();

    fireEvent.click(within(card).getByRole("button", { name: "Allow once" }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-approve", "--item", "chat-000ask1", "--request", "req-7", "--option", "allow-once"]));
    expect(await within(screen.getByRole("article", { name: ASKED })).findByText("Answered: Allow once")).toBeInTheDocument();
    expect(within(screen.getByRole("article", { name: ASKED })).queryByRole("button", { name: "Allow once" })).not.toBeInTheDocument();
    expect(await screen.findByText("Devin is working…")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-cancel", "--item", "chat-000ask1"]));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Stop" })).not.toBeInTheDocument());
  });

  it("answers a Cursor question with one of its options and shows a plan's text with Approve and Reject", async () => {
    const asked = { at: "2026-12-04T18:31:10+00:00", status: "waiting" as const };
    const host = renderWithFakeHost({
      openOnReady: "/hillclimbs/chat/chat-000ask1",
      chatItems: {
        "chat-000ask1": (items) => [
          items[0],
          { ...asked, seq: 2, kind: "question", request_id: "q-1", title: "Which split?", options: [{ option_id: "dev", name: "Dev", kind: "" }, { option_id: "test", name: "Test", kind: "" }] },
          {
            ...asked,
            seq: 3,
            kind: "plan",
            request_id: "p-1",
            title: "Hill climb",
            text: "Draft every reply, then judge them blind.",
            options: [
              { option_id: "approve", name: "Approve", kind: "allow_once" },
              { option_id: "reject", name: "Reject", kind: "reject_once" },
            ],
          },
        ],
      },
    });
    const question = await screen.findByRole("article", { name: "Which split?" });
    expect(question).toHaveTextContent("Devin asks you");
    const plan = within(screen.getByRole("log", { name: "Conversation" })).getByRole("article", { name: "Hill climb" });
    expect(plan).toHaveTextContent("Devin proposes a plan");
    expect(plan).toHaveTextContent("Draft every reply, then judge them blind.");
    expect(within(plan).getByRole("button", { name: "Approve" })).toBeInTheDocument();
    expect(within(plan).getByRole("button", { name: "Reject" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "2 requests waiting" })).toBeInTheDocument();

    fireEvent.click(within(question).getByRole("button", { name: "Dev" }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-approve", "--item", "chat-000ask1", "--request", "q-1", "--option", "dev"]));
    expect(await within(screen.getByRole("article", { name: "Which split?" })).findByText("Answered: Dev")).toBeInTheDocument();
  });

  it("stops the agent's turn with Esc in the box, keeping what the box holds", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    const card = await screen.findByRole("article", { name: ASKED });
    fireEvent.click(within(card).getByRole("button", { name: "Allow once" }));
    expect(await screen.findByText("Devin is working…")).toBeInTheDocument();
    const box = screen.getByRole("textbox", { name: "Message" });
    dom.input(box, { target: { value: "Wait, use March" } });
    flush();
    expect(screen.getByText("Enter steers · ⌘↵ queues · Esc stops")).toBeInTheDocument();
    dom.keyDown(box, { key: "Escape" });
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-cancel", "--item", "chat-000ask1"]));
    expect(box).toHaveValue("Wait, use March");
  });

  it("stops the agent's turn with Stop or Esc while it waits on a permission request", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    await screen.findByRole("article", { name: ASKED });
    expect(screen.getByRole("button", { name: "1 request waiting" })).toBeInTheDocument();
    const box = screen.getByRole("textbox", { name: "Message" });
    dom.input(box, { target: { value: "Never mind" } });
    flush();
    expect(screen.getByText("Enter steers · ⌘↵ queues · Esc stops")).toBeInTheDocument();
    dom.keyDown(box, { key: "Escape" });
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-cancel", "--item", "chat-000ask1"]));
    expect(box).toHaveValue("Never mind");
    await waitFor(() => expect(screen.queryByRole("button", { name: "Stop" })).not.toBeInTheDocument());
  });

  it("stops the agent's turn with the Stop button while it waits on a permission request", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    await screen.findByRole("article", { name: ASKED });
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-cancel", "--item", "chat-000ask1"]));
    // The request the turn ended without an answer offers nothing more.
    expect(await within(screen.getByRole("article", { name: ASKED })).findByText("Not answered: the agent's turn ended first.")).toBeInTheDocument();
  });

  it("sends what the user writes with chat-send and shows it while the agent picks it up", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-0000new" });
    const log = await screen.findByRole("log", { name: "Conversation" });
    const box = screen.getByRole("textbox", { name: "Message" });
    expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();

    fireEvent.input(box, "Use my Slack and GitHub replies");
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-send", "--item", "chat-0000new", "Use my Slack and GitHub replies"]));
    expect(await within(log).findByRole("article", { name: "Your message" })).toHaveTextContent("Use my Slack and GitHub replies");
    await waitFor(() => expect(box).toHaveValue(""));
    expect(screen.getByText("Waiting for the agent…")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop" })).toBeInTheDocument();
  });

  it("shows messages queued while the agent works under the conversation, and Send now steers with one", async () => {
    const host = renderWithFakeHost({
      openOnReady: "/hillclimbs/chat/chat-000ask1",
      chatItems: { "chat-000ask1": (items) => [...items, { seq: 99, at: "2026-12-04T18:40:00+00:00", kind: "queued", status: "queued", queue_id: "q-1", text: "Also check the Slack replies" }] },
    });
    const queue = await screen.findByRole("region", { name: "Queued messages" });
    expect(queue).toHaveTextContent("Also check the Slack replies");
    expect(within(screen.getByRole("log", { name: "Conversation" })).queryByText("Also check the Slack replies")).not.toBeInTheDocument();
    dom.click(within(queue).getByRole("button", { name: /Send now/ }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-steer", "--item", "chat-000ask1", "--queue", "q-1"]));
  });

  it("sends one steer for a double-pressed Send now", async () => {
    const host = renderWithFakeHost({
      openOnReady: "/hillclimbs/chat/chat-000ask1",
      chatItems: { "chat-000ask1": (items) => [...items, { seq: 99, at: "2026-12-04T18:40:00+00:00", kind: "queued", status: "queued", queue_id: "q-1", text: "Also check the Slack replies" }] },
    });
    const queue = await screen.findByRole("region", { name: "Queued messages" });
    const sendNow = within(queue).getByRole("button", { name: /Send now/ });
    dom.click(sendNow);
    dom.click(sendNow);
    await waitFor(() => expect(screen.queryByRole("region", { name: "Queued messages" })).not.toBeInTheDocument());
    expect(host.calls().filter((call) => call[0] === "chat-steer")).toHaveLength(1);
    expect(screen.queryByText("Not changed:")).not.toBeInTheDocument();
  });

  it("says nothing when Send now or Remove finds the message already sent, and reads the chat again", async () => {
    // The daemon sends the queued message after the page's first read, before the user acts on it.
    let reads = 0;
    const queuedThenSent = (items: ChatItem[]): ChatItem[] =>
      reads++ === 0
        ? [...items, { seq: 99, at: "2026-12-04T18:40:00+00:00", kind: "queued", status: "queued", queue_id: "q-1", text: "Also check the Slack replies" }]
        : [...items, { seq: 99, at: "2026-12-04T18:40:00+00:00", kind: "user", text: "Also check the Slack replies" }];
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1", chatItems: { "chat-000ask1": queuedThenSent } });
    const queue = await screen.findByRole("region", { name: "Queued messages" });
    dom.click(within(queue).getByRole("button", { name: /Remove/ }));
    await waitFor(() => expect(screen.queryByRole("region", { name: "Queued messages" })).not.toBeInTheDocument());
    expect(host.calls()).toContainEqual(["chat-queue-remove", "--item", "chat-000ask1", "--queue", "q-1"]);
    expect(within(screen.getByRole("log", { name: "Conversation" })).getByText("Also check the Slack replies")).toBeInTheDocument();
    expect(screen.queryByText("Not changed:")).not.toBeInTheDocument();
  });

  it("steers with Enter and queues with ⌘Enter while the agent works", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    const box = await screen.findByRole("textbox", { name: "Message" });
    dom.input(box, { target: { value: "Use only the last 30 days" } });
    flush();
    expect(screen.getByText("Enter steers · ⌘↵ queues · Esc stops")).toBeInTheDocument();
    dom.keyDown(box, { key: "Enter", metaKey: true });
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-send", "--item", "chat-000ask1", "Use only the last 30 days"]));
    await waitFor(() => expect(box).toHaveValue(""));
    expect(await screen.findByRole("region", { name: "Queued messages" })).toHaveTextContent("Use only the last 30 days");
    dom.input(box, { target: { value: "Stop and check the dates first" } });
    flush();
    dom.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-steer", "--item", "chat-000ask1", "Stop and check the dates first"]));
  });
});

describe("a chat's experiment panel", () => {
  const study = fixtures.thinkingStudyCard();
  const studyChat = fixtures.thinkingStudyChat();
  const withStudy = {
    experiments: [study, ...fixtures.experimentCards()],
    experimentResults: (card: ExperimentCard) => (card.experiment_id === study.experiment_id ? fixtures.thinkingStudyResults(card) : fixtures.experimentResults(card)),
    chats: [studyChat, ...fixtures.chatCards()],
    chatItems: { [studyChat.chat_id]: () => fixtures.thinkingStudyChatItems(studyChat) },
    openOnReady: `/hillclimbs/chat/${studyChat.chat_id}`,
  };
  const key = (element: Element, name: string, extra: KeyboardEventInit = {}) => (dom.keyDown(element, { key: name, ...extra }), flush());

  it("folds to a rail that says what it holds, opens again by click or ⌘\\, and Esc folds it", async () => {
    renderWithFakeHost(withStudy);
    const panel = await screen.findByRole("complementary", { name: "Experiment" });
    await within(panel).findByRole("figure", { name: "opus-high orders the most rung pairs right" });
    fireEvent.click(within(panel).getByRole("button", { name: "Fold ▸" }));
    expect(panel).not.toBeVisible();
    const rail = screen.getByRole("button", { name: /^Experiment · Done · Does more thinking make Opus a better judge\?/ });
    expect(rail).toHaveFocus();
    expect(globalThis.localStorage.getItem("golem.hillclimb.experiment-panel")).toBe("0");

    fireEvent.click(rail);
    expect(panel).toBeVisible();
    key(document.body, "Escape");
    expect(panel).not.toBeVisible();
    key(document.body, "\\", { metaKey: true });
    expect(panel).toBeVisible();
  });

  it("puts a finished study's result first, then its plan, cost, and progress as one line each, calling the steps judges", async () => {
    renderWithFakeHost(withStudy);
    const panel = await screen.findByRole("complementary", { name: "Experiment" });
    await within(panel).findByRole("figure", { name: "opus-high orders the most rung pairs right" });
    const sections = within(panel)
      .getAllByRole("region")
      .map((region) => region.getAttribute("aria-label"))
      .filter((name) => ["Result", "Plan", "Cost", "Progress"].includes(name ?? ""));
    expect(sections).toEqual(["Result", "Plan", "Cost", "Progress"]);
    expect(within(panel).getByRole("button", { name: /^Plan · / })).toHaveTextContent("Plan · 4 judges compared · tune split");
    expect(within(panel).getByRole("button", { name: /^Progress · / })).toBeInTheDocument();
    expect(within(panel).queryByRole("heading", { name: "Cost" })).not.toBeInTheDocument();
  });

  it("keeps the panel folded in the next chat when storage throws, as in Prompting Time's sandboxed frame", async () => {
    const storage = globalThis.localStorage;
    const denied = () => {
      throw new DOMException("The operation is insecure.", "SecurityError");
    };
    Object.defineProperty(globalThis, "localStorage", { value: { getItem: denied, setItem: denied, clear: () => {} }, configurable: true });
    try {
      const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000done" });
      const panel = await screen.findByRole("complementary", { name: "Experiment" });
      fireEvent.click(within(panel).getByRole("button", { name: "Fold ▸" }));
      expect(panel).not.toBeVisible();

      host.open("/hillclimbs/chat/chat-000ask1");
      expect(await screen.findByRole("heading", { name: "Make agents reply in Slack and on GitHub the way I would" })).toBeInTheDocument();
      expect(document.querySelector("aside.m-hc-panel")).not.toBeVisible();
    } finally {
      Object.defineProperty(globalThis, "localStorage", { value: storage, configurable: true });
    }
  });
});
