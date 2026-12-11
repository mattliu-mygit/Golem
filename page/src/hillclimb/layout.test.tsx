import { fireEvent as dom, screen, waitFor, within } from "@testing-library/dom";
import { flush } from "solid-js";
import { afterEach, describe, expect, it } from "vitest";
import * as fixtures from "../fixtures";
import type { ExperimentCard } from "../shared/types";
import { renderWithFakeHost } from "../test/connect";
import { setLayout } from "./layoutVariant";

// Prototype only: the chat page's layouts B, C, and D (layoutVariant.tsx). Delete with the layouts
// not chosen.

const click = (element: Element) => (dom.click(element), flush());
const key = (element: Element, name: string, extra: KeyboardEventInit = {}) => (dom.keyDown(element, { key: name, ...extra }), flush());

const study = fixtures.thinkingStudyCard();
const studyChat = fixtures.thinkingStudyChat();
const withStudy = {
  experiments: [study, ...fixtures.experimentCards()],
  experimentResults: (card: ExperimentCard) => (card.experiment_id === study.experiment_id ? fixtures.thinkingStudyResults(card) : fixtures.experimentResults(card)),
  chats: [studyChat, ...fixtures.chatCards()],
  chatItems: { [studyChat.chat_id]: () => fixtures.thinkingStudyChatItems(studyChat) },
  openOnReady: `/hillclimbs/chat/${studyChat.chat_id}`,
};

afterEach(() => {
  setLayout("A");
  flush();
  globalThis.localStorage?.clear();
  history.replaceState(null, "", "/");
});

describe("layout B, the chat with a side panel", () => {
  it("folds the experiment to a rail that says what it holds, and opens it again by click or shortcut", async () => {
    setLayout("B");
    renderWithFakeHost(withStudy);
    const panel = await screen.findByRole("complementary", { name: "Experiment" });
    await within(panel).findByText("Steps ranked by the metric you pick");
    click(within(panel).getByRole("button", { name: "Fold ▸" }));
    expect(panel).not.toBeVisible();
    const rail = screen.getByRole("button", { name: /^Experiment · Done · Does more thinking make Opus a better judge\?/ });
    expect(rail).toHaveFocus();

    click(rail);
    expect(panel).toBeVisible();
    key(document.body, "Escape");
    expect(panel).not.toBeVisible();
    key(document.body, "\\", { metaKey: true });
    expect(panel).toBeVisible();
  });
});

describe("layout C, all in the chat", () => {
  it("puts each hill climb in the conversation as a card, the read one drawn compact, and Open shows it over the chat until Esc", async () => {
    setLayout("C");
    renderWithFakeHost(withStudy);
    const log = await screen.findByRole("log", { name: "Conversation" });
    const card = await within(log).findByRole("article", { name: "Experiment 1: Does more thinking make Opus a better judge?" });
    await waitFor(() => expect(card).toHaveTextContent("4 steps, by reasoning"));
    expect(screen.queryByRole("complementary", { name: "Experiment" })).not.toBeInTheDocument();

    click(within(card).getByRole("button", { name: "Open" }));
    const sheet = screen.getByRole("dialog", { name: "Experiment" });
    await within(sheet).findByRole("region", { name: "Result" });
    key(document.body, "Escape");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("says a draft's or a running hill climb's state on its card, after the turn that names it", async () => {
    setLayout("C");
    renderWithFakeHost({ openOnReady: "/hillclimbs/chat/chat-000ask1" });
    const log = await screen.findByRole("log", { name: "Conversation" });
    const running = await within(log).findByRole("article", { name: "Experiment 2: Does stating the point first help drafts?" });
    await waitFor(() => expect(running).toHaveTextContent("10 of 24 calls done, 1 failed"));
    expect(within(log).getByRole("article", { name: "Experiment 1: Do labeled examples help drafts reach your point?" })).toHaveTextContent("A draft");
  });
});

describe("layout D, Chat | Experiment", () => {
  it("switches between the chat and the experiment, each tab saying the other's state", async () => {
    setLayout("D");
    renderWithFakeHost(withStudy);
    await screen.findByRole("log", { name: "Conversation" });
    const experiment = await screen.findByRole("tab", { name: "Experiment · Done" });
    expect(screen.getByRole("tab", { name: "Chat" })).toHaveAttribute("aria-selected", "true");
    click(experiment);
    expect(await screen.findByRole("region", { name: "Result" })).toBeVisible();
    expect(screen.getByRole("log", { name: "Conversation", hidden: true })).not.toBeVisible();
  });
});
