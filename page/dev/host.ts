import { createFakeGolem } from "../src/fakeHost";
import * as fixtures from "../src/fixtures";
import { ANSWER_STUDIES, answerStudyCalls, answerStudyCards, answerStudyChatItems, answerStudyChats, answerStudyDetail, answerStudyResults } from "../src/hillclimb/answerFixtures";
import type { ExperimentCard } from "../src/shared/types";

// Shows the page as Prompting Time will: in an iframe sandboxed to scripts only, so the page talks to
// this window through postMessage alone, here with the fake host. ?route=/hillclimbs/<id> or
// ?route=/providers opens that route once the page is ready. The frame gets this page's query.
const frame = document.createElement("iframe");
frame.title = "Golem";
frame.sandbox.add("allow-scripts");
frame.src = `/index.html${location.search}`;
document.body.append(frame);

const query = new URLSearchParams(location.search);
const study = fixtures.thinkingStudyCard();
const studyChat = fixtures.thinkingStudyChat();
// Two judge studies in the real result format (chat-judges4: no clear winner; chat-judges5: a
// leader, and failed calls), drawn as one answer per question.
const answerChats = answerStudyChats();
const golem = createFakeGolem({
  confirm: (action, args) => window.confirm(`Run ${action} ${args.join(" ")}?`),
  openOnReady: query.get("route") ?? undefined,
  experiments: [...answerStudyCards(), study, ...fixtures.experimentCards()],
  experimentDetail: (card: ExperimentCard) => (ANSWER_STUDIES[card.experiment_id] ? answerStudyDetail(card) : fixtures.experiment(card)),
  experimentResults: (card: ExperimentCard) =>
    ANSWER_STUDIES[card.experiment_id] ? answerStudyResults(card) : card.experiment_id === study.experiment_id ? fixtures.thinkingStudyResults(card) : fixtures.experimentResults(card),
  experimentCalls: (card: ExperimentCard) => (ANSWER_STUDIES[card.experiment_id] ? answerStudyCalls(card) : fixtures.experimentCalls(card)),
  chats: [...answerChats, studyChat, ...fixtures.chatCards()],
  chatItems: {
    [studyChat.chat_id]: () => fixtures.thinkingStudyChatItems(studyChat),
    ...Object.fromEntries(answerChats.map((chat) => [chat.chat_id, () => answerStudyChatItems(chat)])),
  },
});
golem.link.listen((message) => frame.contentWindow?.postMessage(message, "*"));
window.addEventListener("message", (event) => {
  if (event.source === frame.contentWindow) golem.link.post(event.data);
});
