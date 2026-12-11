import type { ChatCardResponse, ChatResponse } from "../shared/api.gen";

// What the chat actions print, as the page reads it: `chats`, `chat-new`, and `chat-read`
// (crates/golem/src/chat/actions.rs).
//
// api.gen.ts renders these actions' output as ChatResponse and ChatCardResponse, but it gives every
// chat item one flat type whose kind-specific fields are all optional. These interfaces split the
// items by `kind`, so the page can tell which fields each kind has. `fitsGenerated` at the bottom
// fails the typecheck when they stop matching the generated types.

/** Where a chat is: `waiting` for the daemon to hand the user's message to the agent, `running` the
 * agent's turn, `needs_you` while the agent waits for an answer to a permission, a question, or a
 * plan, `cancelling` after chat-cancel until the agent stops, or `idle` once the turn ended. */
export type ChatStatus = "idle" | "waiting" | "running" | "needs_you" | "cancelling";

interface ItemBase {
  seq: number;
  at: string;
}

/** What the user sent. */
export interface UserItem extends ItemBase {
  kind: "user";
  text: string;
}

/** The agent's text for one turn, its chunks merged. */
export interface AgentItem extends ItemBase {
  kind: "agent";
  text: string;
}

/** ACP's tool call status. */
export type ToolStatus = "pending" | "in_progress" | "completed" | "failed";

/** One tool call, updated in place by its id as the agent reports it. `tool_kind` is ACP's tool
 * kind, such as "read", "edit", or "execute"; the page leaves ACP's catch-all "other" off. */
export interface ToolItem extends ItemBase {
  kind: "tool";
  tool_call_id: string;
  title: string;
  tool_kind?: string;
  status: ToolStatus;
}

/** One answer the agent offers; `kind` is ACP's option kind, such as "allow_once" or "reject_once". */
export interface PermissionOption {
  option_id: string;
  name: string;
  kind: string;
}

/** The agent asks permission, asks the user a multiple-choice question (Cursor's
 * cursor/ask_question), or asks approval of a plan (Cursor's cursor/create_plan, with Approve and
 * Reject); `answer` is the chosen option's id, or null until it is answered. `text` is a plan's
 * Markdown, or the questions after a question's first. */
export interface PermissionItem extends ItemBase {
  kind: "permission" | "question" | "plan";
  request_id: string;
  title: string;
  options: PermissionOption[];
  status: "waiting" | "answered" | "cancelled";
  answer?: string;
  text?: string;
}

/** Why something failed, such as the harness exiting. */
export interface ErrorItem extends ItemBase {
  kind: "error";
  text: string;
}

/** A message the user sent while the agent was answering, waiting in the chat's queue; it goes as
 * the next turn once this one ends, or at once with chat-steer. */
export interface QueuedItem extends ItemBase {
  kind: "queued";
  status: "queued";
  queue_id: string;
  text: string;
}

export type ChatItem = UserItem | AgentItem | ToolItem | PermissionItem | ErrorItem | QueuedItem;

/** What `chat-read --item <chat>` prints. `experiments` are the experiments the chat's agent made,
 * newest first. */
export interface ChatDetail {
  format: 1;
  chat_id: string;
  created_at: string;
  error: string | null;
  harness: string;
  /** How many messages wait in the queue. */
  queue: number;
  /** Whether Stop holds the queue until Resume or Send now. */
  queue_held: boolean;
  status: ChatStatus;
  items: ChatItem[];
  experiments: string[];
}

/** One chat as `chats` lists it: `title` is its first message, empty before one is sent. */
export interface ChatCard {
  chat_id: string;
  created_at: string;
  harness: string;
  status: ChatStatus;
  title: string;
  experiments: string[];
}

/** What `chats` prints, newest first. */
export interface ChatList {
  format: 1;
  chats: ChatCard[];
}

/** What `chat-new` prints. */
export interface NewChat {
  format: number;
  chat_id: string;
}

// These shapes must stay assignable to the generated types the actions are checked against.
export const fitsGenerated = (detail: ChatDetail, card: ChatCard): [ChatResponse, ChatCardResponse] => [detail, card];
