import { createMemo, createSignal, flush, For, onSettled, Show } from "solid-js";
import { AgentChat, EmptyState, ErrorNotice, type ChatReply } from "solid-ditto/chat";
import { Markdown } from "solid-ditto";
import { VIEW_FENCE, ViewBlock } from "solid-ditto/viz";
import { PageHeader } from "../PageHeader";
import { CallError } from "solid-ditto/plugin-page";
import { plural } from "../format";
import type { ExperimentCard } from "../shared/types";
import { createNarrowFold } from "../narrowFold";
import { rememberedOpen } from "../remembered";
import type { PageStore } from "../store";
import type { ChatDetail } from "./chatTypes";
import { ClimbHistory } from "./charts/ClimbHistory";
import { ExperimentPage, NotRead } from "./ExperimentPage";
import { climbColor, climbPoints, oldestFirst } from "./vizTypes";
import { CHAT_STATUS_WORDS, harnessName, STATUS_WORDS, verdictWords } from "./words";

const PANEL_KEY = "golem.hillclimb.experiment-panel";
/** Narrower than this, the chat and the experiment's panel (at least 512px, app.css) don't both fit
 * side by side. */
const PANEL_FITS_REM = 52;
const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
/** The agent's ditto-view blocks as charts, drawn compact; one still arriving says "Drawing chart…". */
const FENCES = {
  [VIEW_FENCE]: (fence: { code: string; closed: boolean }) => <ViewBlock source={fence.code} streaming={!fence.closed} mode="compact" />,
};

/** The arguments of chat-approve for `reply`. */
function answerArgs(request: string, reply: ChatReply): string[] {
  if ("answers" in reply) return ["--request", request, ...reply.answers.flatMap((answer) => ["--answer", answer])];
  return ["--request", request, "--option", reply.option, ...(reply.guidance === undefined ? [] : ["--guide", reply.guidance])];
}

/** One chat with the orchestrator agent, once chat-read for it is read. */
export function ChatPage(props: { store: PageStore; chatId: string }) {
  const store = props.store;
  return (
    <Show
      when={store.state.chat?.chat_id === props.chatId ? store.state.chat : null}
      fallback={
        <div class="m-column">
          <Show when={store.state.loadError} fallback={<p class="m-hint" role="status">Reading the chat…</p>}>
            {(error) => <NotRead store={store} error={error()} />}
          </Show>
        </div>
      }
    >
      {(chat) => <ChatBody store={store} chat={chat()} />}
    </Show>
  );
}

/**
 * The chat in a centered reading column, and on the right a panel with the hill climbs the chat's
 * agent made, which folds to a rail naming the shown one and its status: a click on either, ⌘\
 * (Ctrl+\), or Esc for the open panel folds or opens it, and the page keeps the choice. With
 * more than one hill climb, the climb chart and a list of them, newest first, pick the one shown
 * below, the newest until the user picks another; the pick stays while the agent writes. The shown
 * one has its plan, progress, and result as its own page shows them; with none, a line says the
 * agent will plan one. The chat is solid-ditto's AgentChat over eevee-chat's format: the user's
 * and the agent's messages, its tool steps, the approvals and questions it waits on, whose answers
 * Prompting Time confirms, notes, and each turn's end, with the queue and the composer, which
 * sends, steers, queues, or stops. The agent's ditto-view blocks draw compact, and Maximize on one
 * of them, or on a chart in the shown result, opens Ditto's dialog with it drawn full. Delete chat,
 * in the ⋯ menu, deletes the chat after Prompting Time's confirmation and goes to the Hill climbs
 * list; its hill climbs stay. Too narrow for both side by side, the panel starts folded whatever
 * the choice, and opened it covers the chat until Fold.
 */
function ChatBody(props: { store: PageStore; chat: ChatDetail }) {
  const chat = () => props.chat;
  const agent = () => harnessName(chat().harness);
  const title = () => {
    const first = chat().chat.items.find((item) => item.kind === "user");
    return first?.kind === "user" ? first.text : "";
  };
  /** Why the last action on the chat failed. */
  const [notice, setNotice] = createSignal<{ title: string; why: string } | null>(null);
  /** Runs a chat action, saying why it failed, unless the user cancelled Prompting Time's
   * confirmation, which is their choice. `title` heads the failure. */
  const act = async (title: string, action: Parameters<PageStore["chatAction"]>[0], args: string[] = []) => {
    setNotice(null);
    try {
      await props.store.chatAction(action, chat().chat_id, args);
    } catch (failure) {
      if (!(failure instanceof CallError && failure.failure.stage === "cancelled")) setNotice({ title, why: message(failure) });
    }
  };
  /** The hill climb shown on the right: the one the user picked while the chat links it, else the newest. */
  const shownId = () => {
    const picked = props.store.state.chatShown;
    return picked !== null && chat().experiments.includes(picked) ? picked : (chat().experiments[0] ?? null);
  };
  const climb = () => props.store.state.chatClimb;
  // Whether the experiment's panel is open or folded to its rail, as rememberedOpen keeps it.
  const [panelChosen, setPanelChosen] = rememberedOpen(PANEL_KEY);
  const fit = createNarrowFold(PANEL_FITS_REM);
  const panelOpen = () => (fit.narrow() ? fit.opened() : panelChosen());
  const setPanelOpen = (open: boolean) => (fit.narrow() ? fit.setOpened(open) : setPanelChosen(open));
  let rail: HTMLButtonElement | undefined;
  let fold: HTMLButtonElement | undefined;
  const openPanel = () => {
    setPanelOpen(true);
    flush();
    fold?.focus();
  };
  const foldPanel = () => {
    setPanelOpen(false);
    flush();
    rail?.focus();
  };
  const togglePanel = () => (panelOpen() ? foldPanel() : openPanel());
  const points = createMemo(() => climbPoints(climb()));
  const pick = (experimentId: string) => props.store.showChatExperiment(experimentId);
  const remove = async () => {
    if (props.store.heldNow()) return;
    setNotice(null);
    try {
      await props.store.deleteChat(chat().chat_id);
    } catch (failure) {
      // Cancelling Prompting Time's confirmation is the user's choice, not a failure.
      if (!(failure instanceof CallError && failure.failure.stage === "cancelled")) setNotice({ title: "Not deleted:", why: message(failure) });
    }
  };
  const onMenu = (value: string) => {
    if (value === "delete") void remove();
    else if (value === "back") props.store.open("/hillclimbs");
    else if (value === "panel") togglePanel();
    else props.store.refresh();
  };

  onSettled(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "\\" && (event.metaKey || event.ctrlKey)) {
        event.preventDefault();
        togglePanel();
        return;
      }
      const target = event.target instanceof HTMLElement ? event.target : null;
      if (event.key !== "Escape" || event.defaultPrevented || target?.closest("textarea, input, select, [role=menu]")) return;
      if (panelOpen()) {
        event.preventDefault();
        foldPanel();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  });
  /** The shown hill climb's card: from the chat's climb, else from its detail once read. */
  const shownCard = (): { question: string; status: ExperimentCard["status"] } | null => {
    const id = shownId();
    if (id === null) return null;
    const card = climb().find((found) => found.experiment_id === id);
    if (card) return card;
    const read = props.store.state.experiment?.detail;
    return read?.experiment_id === id ? read : null;
  };
  /** The shown hill climb, with the climb chart and picker above it when the chat has more than
   * one. */
  const experiment = () => (
    <div class="m-hc-side-body">
      <Show when={props.store.state.chatPanelError}>
        {(error) => (
          <p class="m-error" role="alert">
            {error()}
          </p>
        )}
      </Show>
      <Show when={climb().length > 1}>
        <section class="m-panel" aria-label="Climb">
          <h2 class="m-panel-title">Climb · {plural(climb().length, "experiment")}</h2>
          <ClimbHistory points={points()} picked={shownId()} action="Show it below" onOpen={pick} />
          <ExperimentPicker cards={climb()} picked={shownId()} onPick={pick} />
        </section>
      </Show>
      <Show
        when={shownId()}
        keyed
        fallback={
          <section class="m-panel" aria-label="Hill climb">
            <EmptyState title="No experiment yet; the agent will plan one">Its plan, progress, and result show here as it works.</EmptyState>
          </section>
        }
      >
        {(id: string) => <ExperimentPage store={props.store} experimentId={id} embedded />}
      </Show>
    </div>
  );
  const menu = () => [
    { value: "back", label: "Back to hill climbs" },
    { value: "panel", label: "Experiment panel", type: "checkbox" as const, checked: panelOpen(), description: "⌘\\ opens or folds it; Esc folds it" },
    { value: "refresh", label: "Read again" },
    // Last, away from Back, so a slip on the first item doesn't ask to delete.
    { value: "delete", label: "Delete chat", disabled: props.store.held(), description: "Its hill climbs stay" },
  ];

  return (
    <article class="m-hc-chat-page">
      <PageHeader
        title={title() || "Untitled chat"}
        menuLabel={`More actions for ${chat().chat_id}`}
        meta={
          <>
            <span class={{ "m-warning": chat().chat.status === "needs_you" }}>{CHAT_STATUS_WORDS[chat().chat.status]}</span>
            <span class="m-mono">
              {" "}
              · {agent()} · {chat().chat_id}
            </span>
          </>
        }
        menu={menu()}
        onMenu={onMenu}
      />
      <div class="m-hc-railed" ref={fit.observe} data-panel={!panelOpen() ? "folded" : fit.narrow() ? "cover" : "open"}>
        <section class="m-hc-chat" aria-label="Chat">
          <Show when={notice()}>{(shown) => <ErrorNotice title={shown().title}>{shown().why}</ErrorNotice>}</Show>
          <AgentChat
            state={chat().chat}
            renderText={(text) => <Markdown content={text()} fences={FENCES} />}
            empty={
              <EmptyState title="What do you want agents to do better?">
                Plain words are fine. {agent()} looks at your data and plans a hill climb, which you start; the plan and result show on the right.
              </EmptyState>
            }
            actions={{
              send: (text) => void act("Not sent:", "chat-send", [text]),
              steer: (steered) => void act("Not sent:", "chat-steer", "text" in steered ? [steered.text] : ["--queue", steered.queued]),
              stop: () => void act("Not stopped:", "chat-cancel"),
              answer: (request, reply) => void act("Not answered:", "chat-approve", answerArgs(request, reply)),
              queueEdit: (id, text) => void act("Not changed:", "chat-queue-edit", ["--queue", id, text]),
              queueRemove: (id) => void act("Not changed:", "chat-queue-remove", ["--queue", id]),
              queueResume: () => void act("Not changed:", "chat-queue-resume"),
            }}
          />
        </section>
        <button type="button" class="m-hc-rail" ref={(element: HTMLButtonElement) => (rail = element)} hidden={panelOpen()} aria-expanded="false" onClick={openPanel}>
          <span class="m-hc-rail-arrow" aria-hidden="true">
            ◂
          </span>
          <span class="m-hc-rail-label">
            Experiment
            <Show when={shownCard()} fallback=" · none yet">
              {(card) => (
                <>
                  {" · "}
                  <span class={{ "m-failed": card().status === "failed" }}>{STATUS_WORDS[card().status]}</span> · {card().question || "Untitled hill climb"}
                </>
              )}
            </Show>
          </span>
        </button>
        <aside class="m-hc-panel" aria-label="Experiment" hidden={!panelOpen()}>
          <div class="m-hc-panel-bar">
            <button type="button" class="m-hc-fold" ref={(element: HTMLButtonElement) => (fold = element)} aria-expanded="true" onClick={foldPanel}>
              Fold ▸
            </button>
          </div>
          {experiment()}
        </aside>
      </div>
    </article>
  );
}

/**
 * The chat's hill climbs, newest first, each in its climb color with its number, as the climb chart
 * shows them, its question, status, and verdict in words; a click shows it below. Keyed by hill
 * climb, so a read again keeps each row and the focus on it.
 */
function ExperimentPicker(props: { cards: readonly ExperimentCard[]; picked: string | null; onPick: (experimentId: string) => void }) {
  const ordered = createMemo(() => oldestFirst(props.cards));
  const newestFirst = () => [...ordered()].reverse();
  const slot = (card: ExperimentCard) => ordered().findIndex((found) => found.experiment_id === card.experiment_id);
  return (
    <ul class="m-hc-picker" aria-label="Experiments">
      <For each={newestFirst()} keyed={(card) => card.experiment_id}>
        {(card) => (
          <li>
            <button
              type="button"
              class="m-hc-pick"
              aria-pressed={props.picked === card().experiment_id ? "true" : "false"}
              aria-label={`${slot(card()) + 1}. ${card().question || "Untitled hill climb"}: ${STATUS_WORDS[card().status]}, ${verdictWords(card())}`}
              onClick={() => props.onPick(card().experiment_id)}
            >
              <i class={`m-climb-swatch ${climbColor(slot(card()))}`} aria-hidden="true" />
              <span class="m-mono">{slot(card()) + 1}.</span>
              <span class="m-hc-pick-question">{card().question || "Untitled hill climb"}</span>
              <span class={{ "m-status": true, "m-failed": card().status === "failed" }}>{STATUS_WORDS[card().status]}</span>
              <span class="m-hc-pick-verdict m-quiet">{verdictWords(card())}</span>
            </button>
          </li>
        )}
      </For>
    </ul>
  );
}
