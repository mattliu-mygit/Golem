import { createMemo, createSignal, flush, For, onSettled, Show, untrack } from "solid-js";
import type { JSX } from "@solidjs/web";
import { ApprovalCard, ChatView, EmptyState, ErrorNotice, Message, Step, Steps, StreamingText, type StepTone } from "solid-ditto/chat";
import { Button, Markdown } from "solid-ditto";
import { VIEW_FENCE, ViewBlock, ViewFigure, type View } from "solid-ditto/viz";
import { PageHeader } from "../PageHeader";
import { plural } from "../run/words";
import type { ExperimentCard } from "../shared/types";
import { rememberedOpen } from "../remembered";
import type { PageStore } from "../store";
import type { ChatDetail, ChatItem, ChatStatus, PermissionItem, PermissionOption, ToolStatus, UserItem } from "./chatTypes";
import { ClimbHistory } from "./charts/ClimbHistory";
import { ExperimentPage } from "./ExperimentPage";
import { climbColor, climbPoints, oldestFirst } from "./vizTypes";
import { CHAT_STATUS_WORDS, harnessName, STATUS_WORDS, TOOL_STATUS_WORDS, verdictWords } from "./words";

const PANEL_KEY = "golem.hillclimb.experiment-panel";
const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

const TOOL_TONES: Record<ToolStatus, StepTone> = { pending: "neutral", in_progress: "running", completed: "done", failed: "failed" };
/** Whether the user answers the item with one of its options. */
const isAsked = (item: ChatItem): item is PermissionItem => item.kind === "permission" || item.kind === "question" || item.kind === "plan";
/** How each kind of request says who asks, after the agent's name, and its title when it has none. */
const ASKS: Record<PermissionItem["kind"], { source: string; title: string }> = {
  permission: { source: "asks", title: "Permission" },
  question: { source: "asks you", title: "Question" },
  plan: { source: "proposes a plan", title: "Plan" },
};

/** One chat with the orchestrator agent, once chat-read for it is read. */
export function ChatPage(props: { store: PageStore; chatId: string }) {
  const store = props.store;
  return (
    <Show
      when={store.state.chat?.chat_id === props.chatId ? store.state.chat : null}
      fallback={
        <Show when={store.state.loadError} fallback={<p class="m-hint" role="status">Reading the chat…</p>}>
          {(error) => (
            <p class="m-error" role="alert">
              {error()}
            </p>
          )}
        </Show>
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
 * agent will plan one. The chat is the conversation the daemon relays to the agent: the user's and
 * the agent's messages, each tool call as a step with its status in words, each permission request
 * as a card whose options answer it, and failures. Under it, a line says what the agent is doing
 * while it isn't the user's turn, and the composer sends a message, the screen's one primary
 * action, or stops the agent's turn while it waits, works, or asks permission. The agent's
 * ditto-view blocks draw compact, and Maximize on one of them, or on a chart in the shown
 * result, opens the panel and draws it full there until Back to experiment.
 */
function ChatBody(props: { store: PageStore; chat: ChatDetail }) {
  const chat = () => props.chat;
  const agent = () => harnessName(chat().harness);
  const title = () => chat().items.find((item): item is UserItem => item.kind === "user")?.text ?? "";
  // Queued messages wait under the conversation, not in it, until the daemon sends them.
  const turnItems = () => chat().items.filter((item) => item.kind !== "queued");
  const queued = () => chat().items.flatMap((item) => (item.kind === "queued" ? [{ id: item.queue_id, text: item.text }] : []));
  const lastSeq = () => turnItems().at(-1)?.seq;
  const [editing, setEditing] = createSignal<string | null>(null);
  // One queue action at a time, with a plain copy as sendingNow has, so a double press sends one.
  const [queueBusy, setQueueBusy] = createSignal(false);
  let queueBusyNow = false;
  const queueAction = async (action: "chat-queue-edit" | "chat-queue-remove" | "chat-queue-resume" | "chat-steer", args: string[]) => {
    if (queueBusyNow) return;
    queueBusyNow = true;
    setQueueBusy(true);
    setNotice(null);
    try {
      await props.store.chatAction(action, chat().chat_id, args);
    } catch (failure) {
      // Send now or Remove on a message the daemon sent before the page read the chat again finds
      // it gone, as the user wanted; chatAction has read the chat by now, so say nothing. A lost
      // edit still says so.
      const queueId = args[0] === "--queue" ? args[1] : undefined;
      const gone = action !== "chat-queue-edit" && queueId !== undefined && !queued().some((entry) => entry.id === queueId);
      if (!gone) setNotice({ title: "Not changed:", why: message(failure) });
    } finally {
      queueBusyNow = false;
      setQueueBusy(false);
    }
  };
  /** The hill climb shown on the right: the one the user picked while the chat links it, else the newest. */
  const shownId = () => {
    const picked = props.store.state.chatShown;
    return picked !== null && chat().experiments.includes(picked) ? picked : (chat().experiments[0] ?? null);
  };
  const climb = () => props.store.state.chatClimb;
  // A chart opened larger, from the chat or the shown result, replaces the right side until Back,
  // which returns the focus to the Maximize button that showed it. The hill climb stays mounted,
  // hidden, so its folds and that button are still there.
  const [larger, setLarger] = createSignal<View | null>(null);
  let opener: HTMLElement | null = null;
  const openLarger = (view: View) => {
    opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setPanelOpen(true);
    setLarger(view);
  };
  const back = () => {
    setLarger(null);
    flush();
    opener?.focus();
    opener = null;
  };
  // Whether the experiment's panel is open or folded to its rail, as rememberedOpen keeps it.
  const [panelOpen, setPanelOpen] = rememberedOpen(PANEL_KEY);
  let rail: HTMLButtonElement | undefined;
  let fold: HTMLButtonElement | undefined;
  const openPanel = () => {
    setPanelOpen(true);
    flush();
    fold?.focus();
  };
  const foldPanel = () => {
    setPanelOpen(false);
    setLarger(null);
    flush();
    rail?.focus();
  };
  const togglePanel = () => (panelOpen() ? foldPanel() : openPanel());
  const points = createMemo(() => climbPoints(climb()));
  const pick = (experimentId: string) => props.store.showChatExperiment(experimentId);
  // Stop shows while the agent has a turn to stop, a permission request it waits on included.
  const stoppable = () => ["waiting", "running", "needs_you"].includes(chat().status);

  const [draft, setDraft] = createSignal("");
  const [sending, setSending] = createSignal(false);
  const [stopping, setStopping] = createSignal(false);
  /** Why the last send or stop failed. */
  const [notice, setNotice] = createSignal<{ title: string; why: string } | null>(null);
  // Plain copies for the handlers, since a signal's write reads back only after its flush and a
  // second press can land before that.
  let sendingNow = false;
  let stoppingNow = false;

  // While the agent works, Enter steers (stops the agent's turn and sends this next), ⌘/Ctrl+Enter
  // queues, and Esc in the box stops the turn, as Stop does.
  const agentBusy = () => ["waiting", "running", "needs_you", "cancelling"].includes(chat().status);
  const send = async (action: "chat-send" | "chat-steer") => {
    const text = draft().trim();
    if (!text || sendingNow) return;
    sendingNow = true;
    setSending(true);
    setNotice(null);
    try {
      await props.store.chatAction(action, chat().chat_id, [text]);
      setDraft("");
    } catch (failure) {
      setNotice({ title: "Not sent:", why: message(failure) });
    } finally {
      sendingNow = false;
      setSending(false);
    }
  };
  const waiting = () => chat().items.filter((item) => isAsked(item) && item.status === "waiting").length;
  // The first unanswered request may have scrolled away: bring it into view and focus its first option.
  const showWaiting = () => {
    const card = document.querySelector<HTMLElement>("article.m-permission[data-waiting]");
    card?.scrollIntoView?.({ block: "center" });
    card?.querySelector<HTMLButtonElement>("button")?.focus({ preventScroll: true });
  };
  const stop = async () => {
    if (stoppingNow) return;
    stoppingNow = true;
    setStopping(true);
    setNotice(null);
    try {
      await props.store.chatAction("chat-cancel", chat().chat_id);
    } catch (failure) {
      setNotice({ title: "Not stopped:", why: message(failure) });
    } finally {
      stoppingNow = false;
      setStopping(false);
    }
  };

  const doing = (status: ChatStatus): JSX.Element | null => {
    if (status === "waiting") return "Waiting for the agent…";
    if (status === "running") return `${agent()} is working…`;
    if (status === "cancelling") return "Stopping…";
    if (status === "needs_you")
      return (
        <>
          <span class="m-warning">Needs you</span>:{" "}
          <button type="button" class="m-link" onClick={showWaiting}>
            {waiting() === 1 ? "1 request waiting" : `${waiting()} requests waiting`}
          </button>
        </>
      );
    return null;
  };
  const onMenu = (value: string) => {
    if (value === "back") props.store.open("/hillclimbs");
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
   * one, or a chart opened larger in its place until Back to experiment. */
  const experiment = () => (
    <>
      <Show when={larger()}>{(shown) => <LargerView view={shown()} onBack={back} backLabel="Back to experiment" />}</Show>
      <div class="m-hc-side-body" hidden={larger() !== null}>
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
          {(id: string) => <ExperimentPage store={props.store} experimentId={id} embedded onOpenLarger={openLarger} />}
        </Show>
      </div>
    </>
  );
  const menu = () => [
    { value: "back", label: "Back to hill climbs" },
    { value: "panel", label: "Experiment panel", type: "checkbox" as const, checked: panelOpen(), description: "⌘\\ opens or folds it; Esc folds it" },
    { value: "refresh", label: "Read again" },
  ];

  return (
    <article class="m-hc-chat-page">
      <PageHeader
        title={title() || "Untitled chat"}
        menuLabel={`More actions for ${chat().chat_id}`}
        meta={
          <>
            <span class={{ "m-warning": chat().status === "needs_you" }}>{CHAT_STATUS_WORDS[chat().status]}</span>
            <span class="m-mono">
              {" "}
              · {agent()} · {chat().chat_id}
            </span>
          </>
        }
        menu={menu()}
        onMenu={onMenu}
      />
      <div class="m-hc-railed">
        <section class="m-hc-chat" aria-label="Chat">
          <ChatView
            items={turnItems()}
            itemKey={(item) => item.seq}
            renderItem={(item) => (
              <ChatEntry
                store={props.store}
                chatId={chat().chat_id}
                agent={agent()}
                item={item()}
                streaming={item().seq === lastSeq() && chat().status === "running"}
                asking={chat().status === "needs_you"}
                onOpenLarger={openLarger}
              />
            )}
            empty={
              <EmptyState title="What do you want agents to do better?">
                Plain words are fine. {agent()} looks at your data, plans a hill climb, and runs it; the plan and result show on the right.
              </EmptyState>
            }
            status={{ label: doing(chat().status) }}
            queue={{
              items: queued(),
              onSendNow: (id) => void queueAction("chat-steer", ["--queue", String(id)]),
              sendNowDisabled: queueBusy(),
              onRemove: (id) => void queueAction("chat-queue-remove", ["--queue", String(id)]),
              editing: editing(),
              onEdit: (id) => setEditing(String(id)),
              onSaveEdit: (id, text) => {
                setEditing(null);
                void queueAction("chat-queue-edit", ["--queue", String(id), text]);
              },
              onCancelEdit: () => setEditing(null),
              // Stop holds the queue, as Cursor and Codex do, until Resume or Send now.
              paused: chat().queue_held ? "you stopped the agent" : null,
              onResume: () => void queueAction("chat-queue-resume", []),
            }}
            value={draft()}
            onInput={setDraft}
            onSubmit={() => void send("chat-send")}
            running={agentBusy()}
            onSteer={() => void send("chat-steer")}
            onQueue={() => void send("chat-send")}
            placeholder={chat().items.length ? "Reply, or change the plan…" : "For example: make agents reply in Slack and on GitHub the way I would"}
            submitDisabled={sending() || !draft().trim()}
            busy={sending()}
            onStop={stoppable() ? () => void stop() : undefined}
            stopDisabled={stopping()}
            notice={notice() ? <ErrorNotice title={notice()!.title}>{notice()!.why}</ErrorNotice> : undefined}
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
 * A chart opened larger, in place of the hill climb (or the chat): `backLabel`, then the chart drawn
 * full. The focus moves to the back button when it opens, and Esc anywhere in it goes back too.
 */
function LargerView(props: { view: View; onBack: () => void; backLabel: string }) {
  let box: HTMLElement | undefined;
  onSettled(() => box?.querySelector("button")?.focus());
  return (
    <section
      ref={(element: HTMLElement) => (box = element)}
      class="m-hc-larger"
      aria-label={`Chart: ${props.view.title}`}
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        event.preventDefault();
        props.onBack();
      }}
    >
      <div class="m-actions">
        <Button onClick={props.onBack}>{props.backLabel}</Button>
      </div>
      <ViewFigure view={props.view} mode="full" />
    </section>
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

/** One chat item as solid-chat-ui draws it. An item's kind never changes, so it is read once,
 * untracked; the fields the agent updates, such as a tool call's status, are read in the JSX. */
function ChatEntry(props: { store: PageStore; chatId: string; agent: string; item: ChatItem; streaming: boolean; asking: boolean; onOpenLarger: (view: View) => void }) {
  // Read once: the chat is reconciled by seq, so an item keeps its object while its fields change.
  const item = untrack(() => props.item);
  // The agent's ditto-view blocks as charts; one still arriving says "Drawing chart…".
  const fences = {
    [VIEW_FENCE]: (fence: { code: string; closed: boolean }) => <ViewBlock source={fence.code} streaming={props.streaming && !fence.closed} mode="compact" onOpenLarger={props.onOpenLarger} />,
  };
  return untrack(() => {
    switch (item.kind) {
      case "user":
        return (
          <Message role="user" author="You" time={item.at}>
            <p class="m-hc-chat-text">{item.text}</p>
          </Message>
        );
      case "agent":
        return (
          <Message role="assistant" author={props.agent} time={item.at}>
            <StreamingText streaming={props.streaming}>
              <Markdown content={item.text} fences={fences} />
            </StreamingText>
          </Message>
        );
      case "tool":
        return (
          <Steps label={`${props.agent} step`}>
            <Step title={item.title || "Tool call"} status={TOOL_STATUS_WORDS[item.status]} tone={TOOL_TONES[item.status]} meta={item.tool_kind === "other" ? undefined : item.tool_kind} />
          </Steps>
        );
      case "permission":
      case "question":
      case "plan":
        return <Permission store={props.store} chatId={props.chatId} agent={props.agent} item={item} asking={props.asking} />;
      case "error":
        return <ErrorNotice title="Failed:">{item.text}</ErrorNotice>;
    }
  });
}

/**
 * The agent asks permission, asks a question, or proposes a plan: a card with each option the
 * agent offers as a button (a plan's are Approve and Reject, under its text), which answers the
 * request with chat-approve while the chat waits on the user, then says which option was chosen.
 * A request the agent's turn ended without an answer says so and offers nothing.
 */
function Permission(props: { store: PageStore; chatId: string; agent: string; item: PermissionItem; asking: boolean }) {
  const [choosing, setChoosing] = createSignal<PermissionOption | null>(null);
  const [failed, setFailed] = createSignal<string | null>(null);
  let choosingNow = false;
  const choose = async (option: PermissionOption) => {
    if (choosingNow) return;
    choosingNow = true;
    setChoosing(option);
    setFailed(null);
    // Once sent, the card keeps saying so, with its buttons off, until the chat read again shows
    // the answer, so a second press can't answer twice.
    try {
      await props.store.chatAction("chat-approve", props.chatId, ["--request", props.item.request_id, "--option", option.option_id]);
    } catch (failure) {
      choosingNow = false;
      setChoosing(null);
      setFailed(message(failure));
    }
  };
  const answer = () => {
    const chosen = props.item.answer;
    return chosen === undefined ? null : (props.item.options.find((option) => option.option_id === chosen)?.name ?? chosen);
  };
  const open = () => props.item.status === "waiting" && props.asking;
  const status = (): JSX.Element | undefined => {
    const chosen = answer();
    if (chosen !== null) return `Answered: ${chosen}`;
    const now = choosing();
    if (now) return `Sending ${now.name}…`;
    const why = failed();
    if (why)
      return (
        <>
          <strong class="m-failed">Failed:</strong> {why}
        </>
      );
    return open() ? undefined : "Not answered: the agent's turn ended first.";
  };
  // Read once: an item's kind never changes.
  const asks = untrack(() => ASKS[props.item.kind]);
  return (
    <ApprovalCard
      class="m-permission"
      data-waiting={props.item.status === "waiting" ? "" : undefined}
      title={props.item.title || asks.title}
      source={`${props.agent} ${asks.source}`}
      actions={
        open() ? (
          <For each={props.item.options}>
            {(option) => (
              <button type="button" class="sc-button" disabled={choosing() !== null} onClick={() => void choose(option)}>
                {option.name}
              </button>
            )}
          </For>
        ) : undefined
      }
      status={status()}
    >
      <Show when={props.item.text}>{(text) => <Markdown content={text()} />}</Show>
    </ApprovalCard>
  );
}
