import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import * as fixtures from "../fixtures";
import type { ExperimentCard } from "../shared/types";
import { CHAT_WINDOW } from "../store";
import { renderWithFakeHost } from "../test/connect";
import type { ChatItem } from "solid-ditto/chat";

// Solid applies updates in a microtask, so each event is followed by flush() to see its effect.
const fireEvent = {
  click: (element: Element) => (dom.click(element), flush()),
  input: (element: Element, value: string) => (dom.input(element, { target: { value } }), flush()),
};

const ASKED = "Run gh api repos/acme/app/pulls/12/comments";
/** A message the user queued while the agent works. */
const QUEUED = [{ id: "q-1", text: "Also check the Slack replies" }];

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
    expect(head(done)).toHaveTextContent("Claude Code");
    expect(head(done)).toHaveTextContent("Done");
    expect(head(done)).toHaveTextContent("3 experiments");
    expect(within(head(other)).getByText("Failed")).toHaveClass("m-failed");
    // The one primary action stays New chat; a group opens its chat with a plain button.
    expect(within(fresh).getByRole("button", { name: "Open chat" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "New chat" }));
    expect(await screen.findByRole("heading", { name: "Untitled chat" })).toBeInTheDocument();
    expect(host.calls()).toContainEqual(["chat-new"]);
    expect(host.calls()).toContainEqual(["chat-read", "--item", "chat-0000new1", "--limit", "80"]);
    expect(screen.getByText("What do you want agents to do better?")).toBeInTheDocument();
    expect(screen.getByText("No experiment yet; the agent will plan one")).toBeInTheDocument();
    // Every chat's heading is "Ask Golem"; the page's header names the agent.
    expect(screen.getByRole("heading", { level: 2, name: "Ask Golem" })).toBeInTheDocument();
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

  it("shows the user's and the agent's messages and its tool steps with their status, beside the chat's newest hill climb", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    const log = await screen.findByRole("log", { name: "Conversation" });
    expect(screen.getByRole("heading", { name: "Make agents reply in Slack and on GitHub the way I would" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^Hill climbs/ })).toHaveAttribute("aria-current", "page");
    expect(within(log).getByRole("article", { name: "Your message" })).toHaveTextContent("Make agents reply in Slack and on GitHub the way I would");
    expect(within(log).getByRole("article", { name: "Assistant message" })).toHaveTextContent("I found 2,410 past situations where you replied");

    const steps = within(log).getByRole("list", { name: "The agent's steps" });
    // Ditto names an MCP tool by its server and words.
    expect(steps).toHaveTextContent("golem · experiment new");
    expect(steps).toHaveTextContent("Done");
    expect(steps).toHaveTextContent("Read ~/notes/voice-corpus/answers");
    expect(steps).toHaveTextContent("Failed");
    expect(screen.getByRole("button", { name: "1 approval waiting" })).toBeInTheDocument();

    // The whole climb sits above the newest of the chat's two hill climbs.
    expect(await screen.findByRole("region", { name: "Climb" })).toHaveTextContent("Climb · 2 experiments");
    // The newest of the chat's two hill climbs, as its own page shows it.
    const climb = screen.getByRole("article", { name: "Hill climb" });
    expect(within(climb).getByRole("heading", { name: "Does stating the point first help drafts?" })).toBeInTheDocument();
    expect(within(climb).getByRole("region", { name: "Progress" })).toHaveTextContent("Full run · 10 of 24 calls succeeded · 1 failed");
    expect(host.calls()).toContainEqual(["experiment-status", "--item", "exp-0000run1"]);
    expect(host.calls()).not.toContainEqual(["experiment-status", "--item", "exp-000draft"]);
  });

  it("shows a note the chat recorded beside the chat's finished hill climb", async () => {
    renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000done" });
    const log = await screen.findByRole("log", { name: "Conversation" });
    expect(log).toHaveTextContent("Golem restarted during this turn, so it stopped.");
    const climb = await screen.findByRole("article", { name: "Hill climb" });
    expect(climb).toHaveTextContent("labeled vs base: +0.22");
    // Under the panel's h2 title, its sections are h3 and theirs h4, as on its own page one level higher.
    expect(within(climb).getByRole("heading", { level: 2, name: "Do past replies help drafts sound like you?" })).toBeInTheDocument();
    expect(within(climb).getByRole("heading", { level: 3, name: "Result" })).toBeInTheDocument();
    expect(within(climb).getByRole("heading", { level: 4, name: "Install" })).toBeInTheDocument();
  });

  it("reads a long chat's newest items first, older ones when asked, and keeps both as the chat is read again", async () => {
    const notes = Array.from({ length: 150 }, (_, at): ChatItem => ({ kind: "note", id: `n${at}`, text: `Note ${at}.` }));
    let added: ChatItem[] = [];
    let fixture = 0;
    const host = renderWithFakeHost({
      openOnReady: "/hillclimbs/chat/chat-000done",
      chatItems: { "chat-000done": (items) => ((fixture = items.length), [...items, ...notes, ...added]) },
    });
    const log = await screen.findByRole("log", { name: "Conversation" });
    expect(await within(log).findByText("Note 149.")).toBeInTheDocument();
    expect(within(log).queryByText("Note 0.")).not.toBeInTheDocument();
    // The title is the chat's first message, which the newest items don't hold.
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent(/^Do past replies help/);

    // AgentChat's Show older messages reads the window before the oldest item shown, Note 70.
    fireEvent.click(screen.getByRole("button", { name: "Show older messages" }));
    expect(await within(log).findByText("Note 69.")).toBeInTheDocument();
    const before = host.calls().find((args) => args[0] === "chat-read" && args.includes("--before"))!;
    expect(before).toEqual(["chat-read", "--item", "chat-000done", "--limit", String(CHAT_WINDOW), "--before", String(fixture + 70)]);

    // The agent writes: the page reads the newest items and the older window again, by its --before.
    added = [{ kind: "assistant", id: "a9", text: "One more thing.", streaming: false }];
    const reads = host.calls().length;
    host.changed(["runs-changed"]);
    expect(await within(log).findByText("One more thing.")).toBeInTheDocument();
    expect(within(log).getByText("Note 69.")).toBeInTheDocument();
    expect(host.calls().slice(reads)).toContainEqual(before);

    // Older again until the first item, which ends the button.
    while (screen.queryByRole("button", { name: "Show older messages" })) {
      fireEvent.click(await waitFor(() => {
        const button = screen.getByRole("button", { name: "Show older messages" });
        expect(button).toBeEnabled();
        return button;
      }));
      await waitFor(() => expect(screen.queryByRole("button", { name: "Loading older messages…" })).not.toBeInTheDocument());
    }
    expect(within(log).getByText("Note 0.")).toBeInTheDocument();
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
    added = [{ kind: "assistant", id: "a9", text: "The second hill climb is planned.", streaming: false }];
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

    // The agent writes and the chat is read again: the pick stays, and its hill climbs, all
    // ended, aren't read again.
    const before = host.calls().length;
    host.changed(["runs-changed"]);
    await waitFor(() => expect(host.calls().slice(before).map(([action]) => action)).toContain("chat-read"));
    await new Promise((resolve) => setTimeout(resolve, 50));
    flush();
    expect(host.calls().slice(before).map(([action]) => action)).toEqual(["chat-read"]);
    // A change it doesn't name reads the picked one, and not the newest.
    host.changed(null);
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

  it("answers an approval through Prompting Time's confirmation, then stops the agent's turn", async () => {
    const confirm = vi.fn(() => true);
    const host = renderWithFakeHost({ confirm, openOnReady: "/hillclimbs/chat/chat-000ask1" });
    const card = await screen.findByRole("article", { name: ASKED });
    expect(within(card).getByRole("button", { name: "Always allow" })).toBeInTheDocument();
    expect(within(card).getByRole("button", { name: "Reject" })).toBeInTheDocument();
    // Stop shows while the agent waits on the approval too.
    expect(screen.getByRole("button", { name: "Stop" })).toBeInTheDocument();

    fireEvent.click(within(card).getByRole("button", { name: "Allow once" }));
    // The page passes the answer only; Prompting Time adds --print and --expect.
    const answered = ["--item", "chat-000ask1", "--request", "req-7", "--option", "allow-once"];
    await waitFor(() => expect(confirm).toHaveBeenCalledWith("chat-approve", answered));
    expect(host.calls()).toContainEqual(["chat-approve", ...answered]);
    expect(await within(screen.getByRole("article", { name: ASKED })).findByText("Answered: Allow once")).toBeInTheDocument();
    expect(within(screen.getByRole("article", { name: ASKED })).queryByRole("button", { name: "Allow once" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-cancel", "--item", "chat-000ask1"]));
  });

  it("rejects with guidance, and says nothing when the confirmation is cancelled", async () => {
    const confirm = vi.fn(() => false);
    renderWithFakeHost({ confirm, openOnReady: "/hillclimbs/chat/chat-000ask1" });
    const card = await screen.findByRole("article", { name: ASKED });
    fireEvent.click(within(card).getByRole("button", { name: "Reject with guidance…" }));
    fireEvent.input(within(card).getByRole("textbox"), "Read only the last 30 days");
    fireEvent.click(within(card).getByRole("button", { name: "Reject and send" }));
    await waitFor(() =>
      expect(confirm).toHaveBeenCalledWith("chat-approve", ["--item", "chat-000ask1", "--request", "req-7", "--option", "reject-once", "--guide", "Read only the last 30 days"]),
    );
    await new Promise((resolve) => setTimeout(resolve, 20));
    flush();
    expect(screen.queryByText("Not answered:")).not.toBeInTheDocument();
    expect(within(screen.getByRole("article", { name: ASKED })).queryByText(/^Answered/)).not.toBeInTheDocument();
  });

  it("answers a question with its answers", async () => {
    const confirm = vi.fn(() => true);
    const host = renderWithFakeHost({
      confirm,
      openOnReady: "/hillclimbs/chat/chat-000ask1",
      chatItems: {
        "chat-000ask1": (items) => [
          items[0],
          {
            kind: "question",
            id: "q-1",
            questions: [{ id: "split", question: "Which split?", options: [{ option_id: "dev", label: "Dev" }, { option_id: "test", label: "Test" }], multiple: false }],
            status: "waiting",
            answers: [],
          },
        ],
      },
    });
    const question = await screen.findByRole("article", { name: "Which split?" });
    fireEvent.click(within(question).getByRole("radio", { name: "Dev" }));
    fireEvent.click(within(question).getByRole("button", { name: "Answer" }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-approve", "--item", "chat-000ask1", "--request", "q-1", "--answer", "dev"]));
  });

  it("stops the agent's turn with Esc in the box while it waits on an approval", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    await screen.findByRole("article", { name: ASKED });
    const box = screen.getByRole("textbox", { name: "Message" });
    dom.input(box, { target: { value: "Never mind" } });
    flush();
    dom.keyDown(box, { key: "Escape" });
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-cancel", "--item", "chat-000ask1"]));
    expect(await screen.findByText("Stopping…")).toBeInTheDocument();
  });

  it("sends what the user writes with chat-send and shows it while the agent picks it up", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-0000new" });
    const log = await screen.findByRole("log", { name: "Conversation" });
    const box = screen.getByRole("textbox", { name: "Message" });
    fireEvent.input(box, "Use my Slack and GitHub replies");
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-send", "--item", "chat-0000new", "Use my Slack and GitHub replies"]));
    expect(await within(log).findByRole("article", { name: "Your message" })).toHaveTextContent("Use my Slack and GitHub replies");
    expect(box).toHaveValue("");
    expect(screen.getByRole("button", { name: "Stop" })).toBeInTheDocument();
  });

  it("says why a message wasn't sent", async () => {
    renderWithFakeHost({
      openOnReady: "/hillclimbs/chat/chat-0000new",
      wait: (action) => (action === "chat-send" ? Promise.reject(new Error("The run database is busy.")) : undefined),
    });
    const box = await screen.findByRole("textbox", { name: "Message" });
    fireEvent.input(box, "Hello");
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(await screen.findByText("Not sent:")).toBeInTheDocument();
    expect(screen.getByText("The run database is busy.")).toBeInTheDocument();
    // The message stays in the box to send again.
    await waitFor(() => expect(box).toHaveValue("Hello"));
  });

  it("keeps a steer's text in the box when it isn't sent", async () => {
    renderWithFakeHost({
      openOnReady: "/hillclimbs/chat/chat-000ask1",
      wait: (action) => (action === "chat-steer" ? Promise.reject(new Error("The run database is busy.")) : undefined),
    });
    const box = await screen.findByRole("textbox", { name: "Message" });
    dom.input(box, { target: { value: "Stop and check the dates first" } });
    flush();
    dom.keyDown(box, { key: "Enter" });
    expect(await screen.findByText("Not sent:")).toBeInTheDocument();
    await waitFor(() => expect(box).toHaveValue("Stop and check the dates first"));
  });

  it("shows queued messages under the conversation; Send now steers with one", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1", chatQueues: { "chat-000ask1": QUEUED } });
    const queue = await screen.findByRole("region", { name: "Queued messages" });
    expect(queue).toHaveTextContent("Also check the Slack replies");
    expect(within(screen.getByRole("log", { name: "Conversation" })).queryByText("Also check the Slack replies")).not.toBeInTheDocument();
    dom.click(within(queue).getByRole("button", { name: /Send now/ }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-steer", "--item", "chat-000ask1", "--queue", "q-1"]));
  });

  it("removes a queued message", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1", chatQueues: { "chat-000ask1": QUEUED } });
    const queue = await screen.findByRole("region", { name: "Queued messages" });
    dom.click(within(queue).getByRole("button", { name: /Remove/ }));
    await waitFor(() => expect(screen.queryByRole("region", { name: "Queued messages" })).not.toBeInTheDocument());
    expect(host.calls()).toContainEqual(["chat-queue-remove", "--item", "chat-000ask1", "--queue", "q-1"]);
  });

  it("steers with Enter and queues with ⌘Enter while the agent works", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    const box = await screen.findByRole("textbox", { name: "Message" });
    dom.input(box, { target: { value: "Use only the last 30 days" } });
    flush();
    dom.keyDown(box, { key: "Enter", metaKey: true });
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-send", "--item", "chat-000ask1", "Use only the last 30 days"]));
    expect(await screen.findByRole("region", { name: "Queued messages" })).toHaveTextContent("Use only the last 30 days");
    dom.input(box, { target: { value: "Stop and check the dates first" } });
    flush();
    dom.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-steer", "--item", "chat-000ask1", "Stop and check the dates first"]));
  });
});

describe("a chat's header and composer", () => {
  it("lists past chats from chat-list, newest activity first, opens one, and starts a chat with New chat", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    expect(await screen.findByRole("heading", { level: 2, name: "Ask Golem" })).toBeInTheDocument();
    expect(document.querySelector(".m-header")).toHaveTextContent("Devin");
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-list"]));
    fireEvent.click(screen.getByRole("button", { name: "Chat history" }));
    const search = await screen.findByRole("combobox", { name: "Search chats" });
    await waitFor(() => expect(screen.getAllByRole("option")).toHaveLength(3));
    expect(screen.getAllByRole("option")[0]).toHaveTextContent("Golem's Hill climbs chat");
    fireEvent.input(search, "past replies");
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-list", "--query", "past replies"]));
    await waitFor(() => expect(screen.getAllByRole("option")).toHaveLength(1));
    fireEvent.click(screen.getByRole("option", { name: /Do past replies help/ }));
    await waitFor(() => expect(document.querySelector(".m-header")).toHaveTextContent("Claude Code · chat-000done"));
    expect(host.calls()).toContainEqual(["chat-read", "--item", "chat-000done", "--limit", "80"]);

    fireEvent.click(screen.getByRole("button", { name: "New chat" }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-read", "--item", "chat-0000new1", "--limit", "80"]));
    expect(host.calls()).toContainEqual(["chat-new"]);
  });

  /** Opens the level chip's menu and chooses `level` ("Full" or "Ask"). */
  const chooseLevel = async (chip: string, level: string) => {
    fireEvent.click(await screen.findByRole("button", { name: chip }));
    fireEvent.click(await screen.findByRole("menuitemradio", { name: new RegExp(`^${level}`) }));
  };

  it("switches the level from the chip's menu: to Ask at once, to Full through Prompting Time's confirmation", async () => {
    const confirm = vi.fn(() => true);
    const host = renderWithFakeHost({ confirm, openOnReady: "/hillclimbs/chat/chat-000ask1" });
    fireEvent.click(await screen.findByRole("button", { name: "Permissions: Full" }));
    expect(await screen.findByRole("menuitemradio", { name: /^Full.*deny list names/ })).toHaveAttribute("aria-checked", "true");
    expect(screen.getByRole("menuitemradio", { name: /^Ask.*Asks before anything its mode doesn't allow/ })).toHaveAttribute("aria-checked", "false");
    fireEvent.click(screen.getByRole("menuitemradio", { name: /^Ask/ }));
    expect(await screen.findByRole("button", { name: "Permissions: Ask" })).toBeInTheDocument();
    expect(host.calls()).toContainEqual(["save-settings", '{"chat_level":"ask"}']);
    expect(confirm).not.toHaveBeenCalled();
    await chooseLevel("Permissions: Ask", "Full");
    expect(await screen.findByRole("button", { name: "Permissions: Full" })).toBeInTheDocument();
    expect(confirm).toHaveBeenCalledWith("chat-level", ["--item", "chat-000ask1", "full"]);
  });

  it("stays at Ask, saying nothing, when going to Full is cancelled", async () => {
    const host = renderWithFakeHost({ confirm: () => false, openOnReady: "/hillclimbs/chat/chat-000ask1" });
    await chooseLevel("Permissions: Full", "Ask");
    await chooseLevel("Permissions: Ask", "Full");
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-level", "--item", "chat-000ask1", "full"]));
    expect(screen.getByRole("button", { name: "Permissions: Ask" })).toBeInTheDocument();
    expect(screen.queryByText("Not changed:")).not.toBeInTheDocument();
  });

  it("shows the context's last turn and the chat's tokens, and sets the size it compacts at with chat-choose", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    fireEvent.click(await screen.findByRole("button", { name: "Context: 53k of 500k tokens before it compacts" }));
    const popover = within(await screen.findByRole("dialog", { name: "Context" }));
    expect(popover.getByText(/^Last turn:/)).toBeInTheDocument();
    expect(popover.getByText(/^This chat:/)).toBeInTheDocument();
    const sizes = within(popover.getByRole("group", { name: "Compacts at" }));
    fireEvent.click(sizes.getByRole("radio", { name: "200k" }));
    await waitFor(() => expect(host.calls().some((call) => call[0] === "chat-choose")).toBe(true));
    const chosen = host.calls().find((call) => call[0] === "chat-choose")!;
    expect(chosen.slice(0, 3)).toEqual(["chat-choose", "--item", "chat-000ask1"]);
    expect(JSON.parse(chosen[3])).toEqual({ ai: "devin", context_budget: 200_000 });
    // The picker no longer offers it.
    dom.keyDown(screen.getByRole("dialog", { name: "Context" }), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Context" })).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: /^Agent: / }));
    await screen.findByRole("group", { name: /^Model/ });
    expect(screen.queryByRole("group", { name: /^Compacts at/ })).toBeNull();
  });

  it("chooses the model from chat-choices, and another AI starts a chat on it", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-choices", "devin"]));
    const picker = await screen.findByRole("button", { name: /^Agent: / });
    fireEvent.click(picker);
    const model = within(await screen.findByRole("group", { name: /^Model/ }));
    fireEvent.click(model.getByRole("menuitemradio", { name: "SWE 2" }));
    await waitFor(() => expect(host.calls().some((call) => call[0] === "chat-choose")).toBe(true));
    const chosen = host.calls().find((call) => call[0] === "chat-choose")!;
    expect(chosen.slice(0, 3)).toEqual(["chat-choose", "--item", "chat-000ask1"]);
    expect(JSON.parse(chosen[3])).toMatchObject({ ai: "devin", model: expect.stringMatching(/^swe-2-/) });
    fireEvent.click(within(screen.getByRole("group", { name: /^AI/ })).getByRole("menuitemradio", { name: "Codex" }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-new", "--ai", "codex"]));
    await waitFor(() => expect(document.querySelector(".m-header")).toHaveTextContent("Codex · chat-0000new1"));
    // Codex runs in its sandbox: no level to switch.
    expect(screen.queryByRole("button", { name: /^Permissions/ })).not.toBeInTheDocument();
  });
});

describe("a chat's picker and empty state", () => {
  it("keeps Ditto's Default row, the AI's own model, and a new chat starts on the setting's model", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-0000new", settings: { chat_harness_model: "swe-2-high" } });
    // A chat with no model runs the AI's own default, whatever the setting says.
    fireEvent.click(await screen.findByRole("button", { name: /^Agent: / }));
    const model = within(await screen.findByRole("group", { name: /^Model/ }));
    const row = model.getByRole("menuitemradio", { name: /^Default/ });
    expect(row).toHaveAttribute("aria-checked", "true");
    expect(row).toHaveTextContent("The AI's own default model");
    expect(screen.queryByText(/Golem's chat model/)).not.toBeInTheDocument();
    dom.keyDown(row, { key: "Escape" });
    fireEvent.click(screen.getByRole("button", { name: "New chat" }));
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-read", "--item", "chat-0000new1", "--limit", "80"]));
    // The new chat records the model, so the picker checks it.
    expect(await screen.findByRole("button", { name: /^Agent: .*SWE 2 High/ })).toBeInTheDocument();
  });

  it.each([
    ["cursor", "Cursor", /^This chat runs Cursor, .*Chat agent model in Settings/],
    ["custom", "Custom agent", /^This chat runs your custom command/],
    // A harness Golem has no words for says only that the picker can't change it.
    ["gemini", "Gemini", /^This chat runs Gemini, whose model Golem's picker can't change/],
  ] as const)("shows a %s chat's agent in a chip where the picker goes, saying why it can't change", async (harness, name, why) => {
    const card = { ...fixtures.chatCards()[0], chat_id: "chat-0other1", harness };
    renderWithFakeHost({ chats: [card, ...fixtures.chatCards()], openOnReady: `/hillclimbs/chat/${card.chat_id}` });
    // Ditto draws a chip with nothing to choose as words, not a button, read as its label.
    const chip = (await screen.findByText(`Agent: ${name}`)).closest(".sc-composer-chip")!;
    expect(chip).toHaveAttribute("data-static");
    expect(chip).toHaveTextContent(name);
    expect(chip).toHaveAttribute("title", expect.stringMatching(why));
    expect(chip).toHaveAttribute("title", expect.stringMatching(/start a new chat/i));
    expect(screen.queryByRole("button", { name: /^Agent: .*(Default|model)/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Context/ })).not.toBeInTheDocument();
    expect(document.querySelector(".m-header")).toHaveTextContent(`${name} · chat-0other1`);
  });

  it("suggests what to ask in an empty chat, and a suggestion sends it", async () => {
    const host = renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-0000new" });
    const suggestions = await screen.findByRole("list", { name: "Or try" });
    const first = within(suggestions).getAllByRole("button")[0];
    const text = first.textContent!;
    fireEvent.click(first);
    await waitFor(() => expect(host.calls()).toContainEqual(["chat-send", "--item", "chat-0000new", text]));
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
    fireEvent.click(within(panel).getByRole("button", { name: "Fold" }));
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
      fireEvent.click(within(panel).getByRole("button", { name: "Fold" }));
      expect(panel).not.toBeVisible();

      host.open("/hillclimbs/chat/chat-000ask1");
      expect(await screen.findByRole("heading", { name: "Make agents reply in Slack and on GitHub the way I would" })).toBeInTheDocument();
      expect(document.querySelector("aside.m-hc-panel")).not.toBeVisible();
    } finally {
      Object.defineProperty(globalThis, "localStorage", { value: storage, configurable: true });
    }
  });
});
