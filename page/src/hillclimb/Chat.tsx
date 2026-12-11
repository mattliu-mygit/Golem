import { createMemo, createSignal, flush, For, Match, onSettled, Show, Switch, untrack } from "solid-js";
import type { JSX } from "@solidjs/web";
import { ApprovalCard, ChatView, EmptyState, ErrorNotice, Message, Step, Steps, StreamingText, type StepTone } from "solid-ditto/chat";
import { Button, Markdown, Tabs } from "solid-ditto";
import { VIEW_FENCE, ViewBlock, ViewFigure, type View } from "solid-ditto/viz";
import { PageHeader } from "../PageHeader";
import { plural } from "../run/words";
import type { ExperimentCard } from "../shared/types";
import type { PageStore } from "../store";
import type { ChatDetail, ChatItem, ChatStatus, PermissionItem, PermissionOption, ToolStatus, UserItem } from "./chatTypes";
import { ClimbHistory } from "./charts/ClimbHistory";
import { climbView } from "./climbView";
import { ExperimentPage } from "./ExperimentPage";
import { layout, LayoutSwitcher } from "./layoutVariant";
import { climbColor, climbPoints, oldestFirst } from "./vizTypes";
import { CHAT_STATUS_WORDS, harnessName, STATUS_WORDS, TOOL_STATUS_WORDS, verdictWords } from "./words";

const WIDTH_KEY = "golem.hillclimb.chat-width";
/** Layout B: whether the experiment panel is open ("1") or folded to its rail ("0"). */
const PANEL_KEY = "golem.hillclimb.experiment-panel";
const MIN_CHAT = 280;
const MIN_SIDE = 320;
// Prompting Time sandboxes the page to an opaque origin, where storage may throw; the width then
// lasts only while the page is open.
const stored = <T,>(use: () => T): T | undefined => {
  try {
    return use();
  } catch {
    return undefined;
  }
};
/** Layout C: a hill climb's card in the conversation, after the chat item that names it. */
interface ClimbEntry {
  kind: "climb";
  key: string;
  experimentId: string;
  /** Its place in the chat's climb, oldest first, from 1. */
  n: number;
}
type Entry = ChatItem | ClimbEntry;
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
 * Prototype F: the chat on the left, and on the right the hill climbs the chat's agent made. With
 * more than one, the climb chart and a list of them, newest first, pick the one shown below, the
 * newest until the user picks another; the pick stays while the agent writes. The shown one has
 * its plan, progress, and result as its own page shows them; with none, a line says the agent will
 * plan one. The chat is the conversation the daemon relays to the agent: the user's and the agent's
 * messages, each tool call as a step with its status in words, each permission request as a card
 * whose options answer it, and failures. Under it, a line says what the agent is doing while it
 * isn't the user's turn, and the composer sends a message, the screen's one primary action, or
 * stops the agent's turn while it waits, works, or asks permission. The agent's ditto-view blocks
 * draw as charts, and Open larger on one of them, or on a chart in the shown result, shows it full
 * size in place of the right side until Back to experiment.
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
  // which returns the focus to the Open larger that showed it. The hill climb stays mounted,
  // hidden, so its folds and that button are still there.
  const [larger, setLarger] = createSignal<View | null>(null);
  let opener: HTMLElement | null = null;
  const openLarger = (view: View) => {
    opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (layout() === "B") setPanelOpen(true);
    setLarger(view);
  };
  const back = () => {
    setLarger(null);
    flush();
    opener?.focus();
    opener = null;
  };
  const points = createMemo(() => climbPoints(climb()));
  const pick = (experimentId: string) => props.store.showChatExperiment(experimentId);
  // The chat column's width, dragged on the divider or moved with the arrow keys, kept per browser.
  let split: HTMLDivElement | undefined;
  const [chatWidth, setChatWidth] = createSignal(Number(stored(() => globalThis.localStorage?.getItem(WIDTH_KEY))) || 420);
  const resize = (width: number) => {
    const most = (split?.clientWidth ?? 1200) - MIN_SIDE;
    const next = Math.round(Math.max(MIN_CHAT, Math.min(width, most)));
    setChatWidth(next);
    stored(() => globalThis.localStorage?.setItem(WIDTH_KEY, String(next)));
  };
  const startResize = (event: PointerEvent) => {
    const divider = event.currentTarget as HTMLElement;
    divider.setPointerCapture(event.pointerId);
    const left = split?.getBoundingClientRect().left ?? 0;
    const move = (moved: PointerEvent) => resize(moved.clientX - left);
    const stop = () => {
      divider.removeEventListener("pointermove", move);
      divider.removeEventListener("pointerup", stop);
    };
    divider.addEventListener("pointermove", move);
    divider.addEventListener("pointerup", stop);
  };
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

  // Prototype: how the page lays out the chat and its experiment, as ?layout= picks (layoutVariant.tsx).
  // B: whether the experiment's panel is open or folded to its rail, kept per browser.
  const [panelOpen, setPanelOpenNow] = createSignal(stored(() => globalThis.localStorage?.getItem(PANEL_KEY)) !== "0");
  const setPanelOpen = (next: boolean) => {
    setPanelOpenNow(next);
    stored(() => globalThis.localStorage?.setItem(PANEL_KEY, next ? "1" : "0"));
  };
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
  // C: the experiment shown over the chat, opened from its card, and the button that opened it.
  const [sheet, setSheet] = createSignal(false);
  let sheetOpener: HTMLElement | null = null;
  const openSheet = (experimentId: string) => {
    sheetOpener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    pick(experimentId);
    setSheet(true);
  };
  const closeSheet = () => {
    setLarger(null);
    setSheet(false);
    flush();
    (sheetOpener ?? opener)?.focus();
    sheetOpener = opener = null;
  };
  // D: which view of the switch shows.
  const [view, setView] = createSignal<"chat" | "experiment">("chat");
  onSettled(() => {
    const onKey = (event: KeyboardEvent) => {
      if (layout() === "B" && event.key === "\\" && (event.metaKey || event.ctrlKey)) {
        event.preventDefault();
        togglePanel();
        return;
      }
      const target = event.target instanceof HTMLElement ? event.target : null;
      if (event.key !== "Escape" || event.defaultPrevented || target?.closest("textarea, input, select, [role=menu]")) return;
      if (layout() === "B" && panelOpen()) {
        event.preventDefault();
        foldPanel();
      } else if (layout() === "C" && (sheet() || larger())) {
        event.preventDefault();
        if (larger() && sheet()) back();
        else closeSheet();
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
  /** C: the chat's items with a card for each of its hill climbs at the end of the agent's turn
   * that first names it, or at the end of the chat, oldest first. */
  const entries = createMemo((): Entry[] => {
    const items = turnItems();
    if (layout() !== "C" || items.length === 0) return items;
    const words = (item: ChatItem) => `${"text" in item ? item.text : ""} ${"title" in item ? item.title : ""}`;
    const after = new Map<number, ClimbEntry[]>();
    [...chat().experiments].reverse().forEach((id, index) => {
      const named = items.findIndex((item) => words(item).includes(id));
      const nextUser = named < 0 ? -1 : items.findIndex((item, at) => at > named && item.kind === "user");
      const at = items[nextUser < 0 ? items.length - 1 : nextUser - 1].seq;
      after.set(at, [...(after.get(at) ?? []), { kind: "climb", key: `climb-${id}`, experimentId: id, n: index + 1 }]);
    });
    return items.flatMap((item) => [item, ...(after.get(item.seq) ?? [])]);
  });

  const conversation = (centered: boolean) => (
    <section class={{ "m-hc-chat": true, "m-hc-chat-centered": centered }} aria-label="Chat">
      <ChatView
        items={entries()}
        itemKey={(entry) => (entry.kind === "climb" ? entry.key : entry.seq)}
        renderItem={(entry) => {
          const first = untrack(entry);
          if (first.kind === "climb")
            return <InlineClimb store={props.store} experimentId={first.experimentId} n={first.n} onOpen={openSheet} onOpenLarger={openLarger} />;
          return (
            <ChatEntry
              store={props.store}
              chatId={chat().chat_id}
              agent={agent()}
              item={entry() as ChatItem}
              streaming={(entry() as ChatItem).seq === lastSeq() && chat().status === "running"}
              asking={chat().status === "needs_you"}
              onOpenLarger={openLarger}
            />
          );
        }}
        empty={
          <EmptyState title="What do you want agents to do better?">
            Plain words are fine. {agent()} looks at your data, plans a hill climb, and runs it; the plan and result show {layout() === "C" ? "here" : layout() === "D" ? "under Experiment" : "on the right"}.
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
  );
  /** The shown hill climb, with the climb chart and picker above it when `picker` and the chat has
   * more than one, or a chart opened larger in its place until `backLabel`. */
  const experiment = (picker: boolean, backLabel: string) => (
    <>
      <Show when={larger()}>{(shown) => <LargerView view={shown()} onBack={back} backLabel={backLabel} />}</Show>
      <div class="m-hc-side-body" hidden={larger() !== null}>
        <Show when={picker && climb().length > 1}>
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
    ...(layout() === "B" ? [{ value: "panel", label: "Experiment panel", type: "checkbox" as const, checked: panelOpen(), description: "⌘\\ opens or folds it; Esc folds it" }] : []),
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
      <Switch>
        <Match when={layout() === "B"}>
          <div class="m-hc-railed">
            <div class="m-hc-main">{conversation(true)}</div>
            <button
              type="button"
              class="m-hc-rail"
              ref={(element: HTMLButtonElement) => (rail = element)}
              hidden={panelOpen()}
              aria-expanded="false"
              onClick={openPanel}
            >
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
              {experiment(true, "Back to experiment")}
            </aside>
          </div>
        </Match>
        <Match when={layout() === "C"}>
          <div class="m-hc-solo">
            {conversation(true)}
            <Show when={sheet() || larger()}>
              <section class="m-hc-sheet" role="dialog" aria-label={larger() ? `Chart: ${larger()!.title}` : "Experiment"}>
                <Show when={!larger()}>
                  <div class="m-hc-sheet-bar">
                    <Button onClick={closeSheet}>Back to chat</Button>
                  </div>
                </Show>
                <div class="m-hc-sheet-body">{experiment(false, sheet() ? "Back to experiment" : "Back to chat")}</div>
              </section>
            </Show>
          </div>
        </Match>
        <Match when={layout() === "D"}>
          <Tabs
            class="m-hc-views"
            label="Chat page view"
            value={view()}
            onChange={(next) => {
              setLarger(null);
              setView(next === "experiment" ? "experiment" : "chat");
            }}
            tabs={[
              { value: "chat", label: chat().status === "needs_you" ? "Chat · Needs you" : "Chat" },
              { value: "experiment", label: shownCard() ? `Experiment · ${STATUS_WORDS[shownCard()!.status]}` : "Experiment · none yet" },
            ]}
          >
            <div class="m-hc-view" hidden={view() !== "chat"}>
              <Show when={larger()}>{(shown) => <LargerView view={shown()} onBack={back} backLabel="Back to chat" />}</Show>
              <div class="m-hc-view-chat" hidden={larger() !== null}>
                {conversation(true)}
              </div>
            </div>
            <div class="m-hc-view m-hc-view-experiment" hidden={view() !== "experiment"}>
              <Show when={view() === "experiment"}>{experiment(true, "Back to experiment")}</Show>
            </div>
          </Tabs>
        </Match>
        <Match when={true}>
          <div class="m-hc-split" ref={(element: HTMLDivElement) => (split = element)} style={{ "grid-template-columns": `${chatWidth()}px 8px minmax(0, 1fr)` }}>
            {conversation(false)}
            <div
              class="m-hc-divider"
              role="separator"
              aria-orientation="vertical"
              aria-label="Resize the chat"
              aria-valuemin={MIN_CHAT}
              aria-valuenow={chatWidth()}
              tabindex={0}
              onPointerDown={startResize}
              onKeyDown={(event) => {
                const step = event.key === "ArrowLeft" ? -24 : event.key === "ArrowRight" ? 24 : 0;
                if (!step) return;
                event.preventDefault();
                resize(chatWidth() + step);
              }}
            />
            <div class="m-hc-side">{experiment(true, "Back to experiment")}</div>
          </div>
        </Match>
      </Switch>
      <LayoutSwitcher />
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
 * Layout C: one of the chat's hill climbs as a card in the conversation: its number in the climb,
 * question, status in words, red when it failed, and Open, which shows it over the chat. The one
 * the page has read draws its result compact; the others say their verdict, or that they have none.
 */
function InlineClimb(props: { store: PageStore; experimentId: string; n: number; onOpen: (experimentId: string) => void; onOpenLarger: (view: View) => void }) {
  const card = () => props.store.state.chatClimb.find((found) => found.experiment_id === props.experimentId) ?? null;
  const read = () => (props.store.state.experiment?.detail.experiment_id === props.experimentId ? props.store.state.experiment : null);
  const question = () => read()?.detail.question || card()?.question || "Untitled hill climb";
  const status = () => read()?.detail.status ?? card()?.status ?? null;
  const shown = createMemo(() => {
    const now = read();
    return now ? climbView(now.detail, now.results) : null;
  });
  const instead = () => {
    const progress = read()?.detail.progress;
    const verdict = card()?.verdict ?? read()?.detail.comparison?.verdict;
    if (verdict) return verdict;
    if (status() === "draft") return "A draft: open it to check the plan and start it.";
    if (progress) return `${progress.succeeded} of ${plural(progress.total_calls, "call")} done${progress.failed ? `, ${progress.failed} failed` : ""}`;
    return status() === "failed" ? "It stopped before a result; open it to see why." : "No result yet.";
  };
  return (
    <article class="m-hc-inline" aria-label={`Experiment ${props.n}: ${question()}`}>
      <header class="m-hc-inline-head">
        <span class="m-mono m-quiet">{props.n}.</span>
        <strong class="m-hc-inline-question">{question()}</strong>
        <Show when={status()}>{(now) => <span class={{ "m-status": true, "m-failed": now() === "failed" }}>{STATUS_WORDS[now()]}</span>}</Show>
        <Button onClick={() => props.onOpen(props.experimentId)}>Open</Button>
      </header>
      <Show when={shown()} fallback={<p class="m-hc-verdict-text m-quiet">{instead()}</p>}>
        {(view) => <ViewFigure view={view()} mode="compact" onOpenLarger={props.onOpenLarger} />}
      </Show>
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

/** One chat item as solid-chat-ui draws it. An item's kind never changes, so it is read once,
 * untracked; the fields the agent updates, such as a tool call's status, are read in the JSX. */
function ChatEntry(props: { store: PageStore; chatId: string; agent: string; item: ChatItem; streaming: boolean; asking: boolean; onOpenLarger: (view: View) => void }) {
  const item = props.item;
  // The agent's ditto-view blocks as charts; one still arriving says "Drawing chart…".
  const fences = {
    [VIEW_FENCE]: (fence: { code: string; closed: boolean }) => <ViewBlock source={fence.code} streaming={props.streaming && !fence.closed} onOpenLarger={props.onOpenLarger} />,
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
  const asks = ASKS[props.item.kind];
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
