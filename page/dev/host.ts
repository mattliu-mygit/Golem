import { createFakeHost } from "../src/fakeHost";
import * as fixtures from "../src/fixtures";
import type { ExperimentCard } from "../src/shared/types";

// Shows the page as Prompting Time will: in an iframe sandboxed to scripts only, so the page talks to
// this window through postMessage alone, here with the fake host. ?route=/runs/<run id> or
// ?route=/providers opens that route once the page is ready, and ?runs=many starts with 150
// invented runs instead of four. The frame gets this page's query, so the page's prototype
// switches (?layout=, ?viz=) work from the address bar, and a switch the page changes is written
// back here.
const frame = document.createElement("iframe");
frame.title = "Golem";
frame.sandbox.add("allow-scripts");
frame.src = `/index.html${location.search}`;
document.body.append(frame);

const query = new URLSearchParams(location.search);
const study = fixtures.thinkingStudyCard();
const studyChat = fixtures.thinkingStudyChat();
const host = createFakeHost((message) => frame.contentWindow?.postMessage(message, "*"), {
  confirm: (action, args) => window.confirm(`Run ${action} ${args.join(" ")}?`),
  openOnReady: query.get("route") ?? undefined,
  runs: query.get("runs") === "many" ? fixtures.manyCards() : undefined,
  experiments: [study, ...fixtures.experimentCards()],
  experimentResults: (card: ExperimentCard) => (card.experiment_id === study.experiment_id ? fixtures.thinkingStudyResults(card) : fixtures.experimentResults(card)),
  chats: [studyChat, ...fixtures.chatCards()],
  chatItems: { [studyChat.chat_id]: () => fixtures.thinkingStudyChatItems(studyChat) },
});
window.addEventListener("message", (event) => {
  if (event.source !== frame.contentWindow) return;
  const data = event.data as { type?: unknown; name?: unknown; value?: unknown } | null;
  if (data?.type === "golem-dev-query" && typeof data.name === "string" && typeof data.value === "string") {
    const url = new URL(location.href);
    url.searchParams.set(data.name, data.value);
    history.replaceState(history.state, "", url);
    return;
  }
  host.receive(event.data);
});
