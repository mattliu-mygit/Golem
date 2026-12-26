import { createEffect, createMemo, createSignal, flush, For, onSettled, Show } from "solid-js";
import { AgentChat, AgentPicker, ChatHistory, ComposerChip, CONTEXT_BUDGETS, EmptyState, ErrorNotice, NewChatButton, Suggestions, type AgentChoice, type AgentChoices, type Ai, type ChatReply, type ChatSummary } from "solid-ditto/chat";
import { ChevronRightIcon, createNarrowFold, Markdown, ShieldIcon } from "solid-ditto";
import { VIEW_FENCE, ViewBlock } from "solid-ditto/viz";
import { PageHeader } from "../PageHeader";
import { CallError } from "solid-ditto/plugin-page";
import { plural } from "../format";
import type { ExperimentCard } from "../shared/types";
import { rememberedOpen } from "../remembered";
import type { PageStore } from "../store";
import type { ChatDetail } from "./chatTypes";
import { ClimbHistory } from "./charts/ClimbHistory";
import { ExperimentPage, NotRead } from "./ExperimentPage";
import { climbColor, climbPoints, oldestFirst } from "./vizTypes";
import { AIS, CHAT_STATUS_WORDS, harnessName, STATUS_WORDS, verdictWords } from "./words";

const PANEL_KEY = "golem.hillclimb.experiment-panel";
/** Narrower than this, the chat and the experiment's panel (at least 512px, app.css) don't both fit
 * side by side. */
const PANEL_FITS_REM = 52;
const message = (error: unknown) => (error instanceof Error ? error.message : String(error));
/** The agent's ditto-view blocks as charts, drawn compact; one still arriving says "Drawing chart…". */
const FENCES = {
  [VIEW_FENCE]: (fence: { code: string; closed: boolean }) => <ViewBlock source={fence.code} streaming={!fence.closed} mode="compact" />,
};

/** What an empty chat suggests asking, each sent as it reads. */
export const SUGGESTED = ["Make my PR review replies sound like me", "Which thinking level writes the best answers?", "Do past replies help drafts sound like me?"] as const;

/** Why a chat on Cursor or a custom command shows its agent where the picker goes, by the chat's harness. */
const FIXED_AGENT: Record<string, string> = {
  cursor: "This chat runs Cursor, whose model Golem's picker can't change: Chat agent model in Settings chooses it as a chat starts. To run another model, start a new chat.",
  custom: "This chat runs your custom command, Chat agent command in Settings, which chooses its own model. To run another agent, start a new chat.",
};
/** The chip's title for a chat on `harness` with no choice: FIXED_AGENT's, or for a harness it
 * doesn't name, that Golem's picker can't change its model. */
export const fixedAgentWhy = (harness: string) =>
  Object.hasOwn(FIXED_AGENT, harness) ? FIXED_AGENT[harness] : `This chat runs ${harnessName(harness)}, whose model Golem's picker can't change. To run another agent, start a new chat.`;

/** The composer's chip's menu: each level a chat's agent runs at, and what it lets the agent do.
 * Choosing Full goes through Prompting Time's confirmation (chat-level) and applies to this chat;
 * choosing Ask applies to every chat at once (save-settings). Both apply from the chat's next
 * message, and new chats start at the level chosen. */
const LEVELS = [
  { value: "full", label: "Full", icon: ShieldIcon, description: "Runs without asking; refuses only what the deny list names (pushes, merges, SSH, your keys)" },
  { value: "ask", label: "Ask", icon: ShieldIcon, description: "Asks before anything its mode doesn't allow" },
] as const;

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
 *
 * The chat's own header holds the past chats (Ditto's ChatHistory over `chat-list`, searching
 * with --query and loading more with --before; one picked opens its page) and New chat. The
 * composer's chip says how the agent runs, Full or Ask, on devin and claude, and its menu switches
 * it: to Ask at once, with every other chat, to Full through Prompting Time's confirmation. The
 * picker by Send chooses the model and effort (Ditto's compact AgentPicker), from the chat's next
 * message, or starts a chat on another AI; beside it Ditto's context ring shows how full the
 * agent's context is, and its popover the last turn's and the chat's tokens and the size the agent
 * compacts at, which chat-choose sets as the choice's `context_budget`. A new chat records Chat
 * agent model in its choice, so the picker checks it; Default is the AI's own model. A chat that
 * keeps no choice (cursor or a custom command) has no Compacts at, and in the picker's place a
 * chip naming its agent says why its model can't change.
 * The chat's heading is "Ask Golem", as every Prompting Time chat's is "Ask <product>", and an empty
 * chat suggests what to ask; picking one sends it.
 */
function ChatBody(props: { store: PageStore; chat: ChatDetail }) {
  const chat = () => props.chat;
  const agent = () => harnessName(chat().harness);
  // From chat-read, since the window of a long chat the page holds may not reach its first message.
  const title = () => chat().title;
  /** Why the last action on the chat failed. */
  const [notice, setNotice] = createSignal<{ title: string; why: string } | null>(null);
  /** Reads the chat's older items for AgentChat, saying why when that fails; the rejection stops
   * AgentChat asking again as the user scrolls, until they press Show older messages. */
  async function loadOlder() {
    try {
      await props.store.loadOlderChat();
    } catch (failure) {
      setNotice({ title: "Older messages not read:", why: message(failure) });
      throw failure;
    }
  }
  /** Runs a chat action, saying why it failed, unless the user cancelled Prompting Time's
   * confirmation, which is their choice. `title` heads the failure. Resolves true once the action
   * ran and false when it didn't, so AgentChat puts a message that wasn't sent back in the box. */
  const act = async (title: string, action: Parameters<PageStore["chatAction"]>[0], args: string[] = []): Promise<boolean> => {
    setNotice(null);
    try {
      await props.store.chatAction(action, chat().chat_id, args);
      return true;
    } catch (failure) {
      if (!(failure instanceof CallError && failure.failure.stage === "cancelled")) setNotice({ title, why: message(failure) });
      return false;
    }
  };
  /** The hill climb shown on the right: the one the user picked while the chat links it, else the newest. */
  const shownId = () => {
    const picked = props.store.state.chatShown;
    return picked !== null && chat().experiments.includes(picked) ? picked : (chat().experiments[0] ?? null);
  };
  const climb = () => props.store.state.chatClimb;

  // The picker's models: the chat's AI's list, read when the AI changes; a stale list is read
  // again from the CLI once a visit.
  const [choices, setChoices] = createSignal<AgentChoices | undefined>(undefined);
  const [loadingModels, setLoadingModels] = createSignal(false);
  const [listError, setListError] = createSignal<string | null>(null);
  const refreshed = new Set<Ai>();
  const listModels = async (ai: Ai, refresh: boolean) => {
    if (refresh) setLoadingModels(true);
    try {
      const listed = await props.store.chatChoices(ai, refresh);
      setListError(null);
      if (chat().choice?.ai === ai) setChoices(listed);
      if (listed.stale && !refreshed.has(ai)) {
        refreshed.add(ai);
        void listModels(ai, true);
      }
    } catch (error) {
      setListError(`Can't list ${AIS.find((known) => known.id === ai)?.label ?? ai}'s models: ${message(error)}`);
    } finally {
      if (refresh) setLoadingModels(false);
    }
  };
  let asked: Ai | undefined;
  createEffect(
    () => chat().choice?.ai,
    (ai) => {
      if (ai === undefined || ai === asked) return;
      asked = ai;
      void listModels(ai, false);
    },
  );
  const choose = (picked: AgentChoice) => void act("Not chosen:", "chat-choose", [JSON.stringify(picked)]);

  // The past chats: the first page for the search, read again when the chat or its status
  // changes, so the list's times and running dots keep up; Load more appends older pages.
  const [chats, setChats] = createSignal<readonly ChatSummary[]>([]);
  const [older, setOlder] = createSignal<string | null>(null);
  const [listing, setListing] = createSignal(false);
  const [historyError, setHistoryError] = createSignal<string | null>(null);
  let query = "";
  let listings = 0;
  const listChats = async (more: boolean) => {
    const number = ++listings;
    setListing(true);
    try {
      const page = await props.store.chatList(query, more ? older() : null);
      if (number !== listings) return;
      setChats(more ? [...chats(), ...page.chats] : page.chats);
      setOlder(page.next);
      setHistoryError(null);
    } catch (error) {
      if (number === listings) setHistoryError(`Can't list the chats: ${message(error)}`);
    } finally {
      if (number === listings) setListing(false);
    }
  };
  createEffect(
    () => `${chat().chat_id} ${chat().chat.status}`,
    () => void listChats(false),
  );
  /** Starts a chat, on `ai` when the picker chose another AI, and opens it. */
  const startChat = async (ai?: Ai) => {
    if (props.store.heldNow()) return;
    setNotice(null);
    try {
      await props.store.newChat(ai);
    } catch (failure) {
      setNotice({ title: "No chat started:", why: message(failure) });
    }
  };
  /** Switches the chat's level; cancelling Prompting Time's confirmation is the user's choice. */
  const switchLevel = async (level: "full" | "ask") => {
    setNotice(null);
    try {
      await props.store.chatLevel(chat().chat_id, level);
    } catch (failure) {
      if (!(failure instanceof CallError && failure.failure.stage === "cancelled")) setNotice({ title: "Not changed:", why: message(failure) });
    }
  };
  // Whether the experiment's panel is open or folded to its rail, as rememberedOpen keeps it.
  const [panelChosen, setPanelChosen] = rememberedOpen(PANEL_KEY);
  const fit = createNarrowFold(PANEL_FITS_REM);
  const panelOpen = () => (fit.narrow() ? fit.opened() : panelChosen());
  const setPanelOpen = (open: boolean) => (fit.narrow() ? (open ? fit.open() : fit.close()) : setPanelChosen(open));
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
          <Show when={listError() ?? historyError()}>
            {(error) => (
              <p class="m-error" role="status">
                {error()}
              </p>
            )}
          </Show>
          <AgentChat
            state={chat().chat}
            label="Message Golem"
            headingLevel={3}
            hasOlder={chat().chat.has_older}
            onLoadOlder={loadOlder}
            placeholder="Ask for a hill climb, or about a result…"
            header={
              <>
                <h2 class="m-hc-chat-heading">Ask Golem</h2>
                <ChatHistory
                  chats={chats()}
                  current={chat().chat_id}
                  ais={AIS}
                  loading={listing()}
                  onOpen={(id) => props.store.open(`/hillclimbs/chat/${encodeURIComponent(id)}`)}
                  onSearch={(text) => {
                    query = text;
                    void listChats(false);
                  }}
                  onMore={older() ? () => void listChats(true) : undefined}
                />
                <NewChatButton disabled={props.store.held()} onClick={() => void startChat()} />
              </>
            }
            composerToolbar={
              <Show when={chat().level}>
                {(level) => (
                  <ComposerChip
                    label={`Permissions: ${level() === "full" ? "Full" : "Ask"}`}
                    items={LEVELS}
                    value={level()}
                    onSelect={(picked) => {
                      if ((picked === "full" || picked === "ask") && picked !== level()) void switchLevel(picked);
                    }}
                  />
                )}
              </Show>
            }
            contextBudgets={chat().choice ? CONTEXT_BUDGETS[chat().choice!.ai] : undefined}
            contextBudget={chat().choice?.context_budget}
            onContextBudget={(size) => {
              const choice = chat().choice;
              if (!choice) return;
              const { context_budget: _, ...rest } = choice;
              choose(size === undefined ? rest : { ...rest, context_budget: size });
            }}
            composerToolbarEnd={
              <Show
                when={chat().choice}
                fallback={
                  <ComposerChip label={`Agent: ${agent()}`} title={fixedAgentWhy(chat().harness)}>
                    {agent()}
                  </ComposerChip>
                }
              >
                {(choice) => (
                  <AgentPicker
                    variant="compact"
                    ais={AIS}
                    choice={choice()}
                    choices={choices()}
                    loading={loadingModels()}
                    onChoose={choose}
                    onNewChat={(ai) => void startChat(ai)}
                    onRefresh={() => void listModels(choice().ai, true)}
                  />
                )}
              </Show>
            }
            renderText={(text) => <Markdown content={text()} fences={FENCES} />}
            empty={
              <EmptyState
                title="What do you want agents to do better?"
                actions={<Suggestions label="Or try" items={SUGGESTED} onPick={(text) => void act("Not sent:", "chat-send", [text])} />}
              >
                Plain words are fine. {agent()} looks at your data and plans a hill climb, which you start; the plan and result show on the right.
              </EmptyState>
            }
            actions={{
              send: (text) => act("Not sent:", "chat-send", [text]),
              steer: (steered) => act("Not sent:", "chat-steer", "text" in steered ? [steered.text] : ["--queue", steered.queued]),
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
            <button type="button" class="m-hc-panel-fold" ref={(element: HTMLButtonElement) => (fold = element)} aria-expanded="true" onClick={foldPanel}>
              Fold{" "}
              <span class="m-caret" aria-hidden="true">
                <ChevronRightIcon />
              </span>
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
