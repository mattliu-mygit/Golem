// The messages between Golem's page and Prompting Time, page protocol 2, which
// prompting-time-plugin.json names as page.protocol. Prompting Time hosts the page in an iframe
// sandboxed to scripts only, so the page reaches nothing else: no network, no Golem server. Every
// message is a JSON object with `version` 2, `type`, and only the fields its type lists; Prompting
// Time drops a message that does not fit, and so does the page.
//
// Page -> host:
//   ready                      The page listens. The host then sends the route the user opened, if any.
//   call {id, action, args}    Runs one of the manifest's actions with args after its command. The host
//                              answers with result or error, with the call's id as reply_to. An action
//                              marked confirm (chat-delete) runs only after the user confirms it in
//                              Prompting Time, which adds --print and --expect itself.
// Host -> page:
//   result {reply_to, json}    What the action printed: JSON when it printed JSON, else the text.
//   error {reply_to?, message, stage?, exit_code?, stderr?}
//                              The action failed or was refused, or the user cancelled the confirmation.
//                              stage says how far the call got: cancelled, preview (the --print of a
//                              confirm action refused), or run; absent when Prompting Time refused the
//                              call itself. When Golem's command refused, exit_code (null on a
//                              signal) and stderr, where it wrote its reason, say how.
//   open {route}               The user opened a blocker of `status`: /providers.
//   changed {files}            Files changed in Golem's state folder, such as runs-changed, or null.
//   theme {mode}               Whether Prompting Time shows light or dark ("light" or "dark"), once the
//                              page is ready and whenever it switches. The page shows the same with
//                              Ditto's applyTheme; before the first one, it follows the
//                              system's setting.
//
// The actions the page calls (bin/golem <action>); those marked * confirm first:
//   providers                  the last provider sign-in check, and the last or waiting sign-in
//   check-providers            checks every provider now and prints the result
//   sign-in* --item <cli> [--device-auth]   runs claude, codex, or devin's login and waits for it to
//                              finish; codex --device-auth shows a link and a one-time code instead
//   sign-in-code --item <cli> --code <code>   types a pasted code into the waiting sign-in
//   sign-in-cancel --item <cli>               stops the waiting sign-in
//   experiments                every hill climb, newest first
//   experiment-status --item <experiment id>    one hill climb: plan, progress, events, comparison
//   experiment-plan --item <id> [--revision <n> <plan JSON>]
//                              a draft's plan and its problems; with --revision, saves a new plan,
//                              exiting 10 when the plan changed since the page read it
//   experiment-results --item <id>              the comparison, accepted arms, most-disagreed items
//   experiment-start* --item <id> --revision <n>, experiment-cancel --item <id>,
//   experiment-resume* --item <id>              start, cancel, and resume a hill climb
//   skill-install* --item <id> --arm <arm> --name <skill> --label <label>
//                              writes an arm's SKILL.md after backing up the skill's folder
//   chats                      every chat with the orchestrator agent, newest first
//   chat-new                   starts a chat with the agent the settings choose
//   chat-read --item <chat id> one chat: its items, status, queue, and hill climbs
//   chat-send --item <id> <text>, chat-approve --item <id> --request <id> --option <id>,
//   chat-cancel --item <id>    sends a message, answers the agent's request, or stops its turn;
//                              the daemon relays each to the agent
//   chat-delete* --item <id>   deletes a chat; its hill climbs stay, no longer linked to it
//   chat-queue-edit --item <id> --queue <id> <text>, chat-queue-remove --item <id> --queue <id>,
//   chat-queue-resume --item <id>, chat-steer --item <id> (--queue <id> | <text>)
//                              changes the messages queued during a turn; chat-steer stops the
//                              turn and sends one next
//   get-settings, save-settings <changes JSON>
//                              reads and saves the settings Prompting Time's Settings tab edits

export const PROTOCOL_VERSION = 2;

/** What get-settings prints and save-settings takes (only the changed fields), described by
 * schemas/plugin-settings.json. */
export type Settings = Record<string, unknown>;

/** `outdated`: older than eevee runs, or its version unreadable, so every call would refuse it. */
export type ProviderState = "signed_in" | "signed_out" | "outdated" | "not_installed" | "unknown";

/** A sign-in the sign-in action runs or ran; `link` is the CLI's fallback sign-in link, or for a
 * Codex device-code sign-in, the page where the user enters `device_code`. */
export interface SignIn {
  provider: string;
  state: "waiting" | "signed_in" | "failed" | "timed_out" | "cancelled" | "stopped";
  started_at: string;
  link: string | null;
  device_code?: string | null;
  asks_for_code: boolean;
  message: string | null;
}

export interface ProviderCheck {
  format: 1;
  checked_at: string | null;
  providers: { id: string; title: string; state: ProviderState; detail: string | null }[];
  /** `providers` prints the last sign-in; `check-providers` leaves it out. */
  sign_in?: SignIn | null;
}

export type PageMessage =
  | { version: typeof PROTOCOL_VERSION; type: "ready" }
  | { version: typeof PROTOCOL_VERSION; type: "call"; id: number; action: string; args: string[] };

/** How far a failed call got, and when Golem's command refused, its exit code and stderr.
 * `truncated` is true when the action succeeded but printed more than the 8 MiB Prompting Time
 * passes to a page, so the page got none of it. */
export type ActionFailure = { stage?: "cancelled" | "preview" | "run"; exit_code?: number | null; stderr?: string; truncated?: true };

/** A failed call as the page's promises reject with it: Golem's reason from its stderr when it
 * refused, else the host's message, and what else the host said. */
export class CallError extends Error {
  constructor(
    message: string,
    readonly failure: ActionFailure = {},
  ) {
    super(message);
  }
}

export type HostUpdate =
  | { type: "result"; reply_to: number; json: unknown }
  | ({ type: "error"; reply_to?: number; message: string } & ActionFailure)
  | { type: "open"; route: string }
  | { type: "changed"; files: string[] | null }
  | { type: "theme"; mode: "light" | "dark" };

export type HostMessage = HostUpdate & { version: typeof PROTOCOL_VERSION };

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** Whether message has exactly the keys required, plus any of optional. */
function hasKeys(message: Record<string, unknown>, required: string[], optional: string[] = []): boolean {
  const keys = Object.keys(message);
  return required.every((key) => keys.includes(key)) && keys.every((key) => required.includes(key) || optional.includes(key));
}

/** The host message in data, or null when it is not one: another version, an unknown type, or a
 * field missing, extra, or of the wrong kind. */
export function readHostMessage(data: unknown): HostMessage | null {
  if (!isRecord(data) || data.version !== PROTOCOL_VERSION) return null;
  switch (data.type) {
    case "result":
      return hasKeys(data, ["version", "type", "reply_to", "json"]) && Number.isSafeInteger(data.reply_to) ? (data as HostMessage) : null;
    case "error":
      return hasKeys(data, ["version", "type", "message"], ["reply_to", "stage", "exit_code", "stderr", "truncated"]) &&
        typeof data.message === "string" &&
        (data.reply_to === undefined || Number.isSafeInteger(data.reply_to)) &&
        (data.stage === undefined || data.stage === "cancelled" || data.stage === "preview" || data.stage === "run") &&
        (data.exit_code === undefined || data.exit_code === null || Number.isSafeInteger(data.exit_code)) &&
        (data.stderr === undefined || typeof data.stderr === "string") &&
        (data.truncated === undefined || data.truncated === true)
        ? (data as HostMessage)
        : null;
    case "open":
      return hasKeys(data, ["version", "type", "route"]) && typeof data.route === "string" && data.route.startsWith("/")
        ? (data as HostMessage)
        : null;
    case "changed":
      return hasKeys(data, ["version", "type", "files"]) &&
        (data.files === null || (Array.isArray(data.files) && data.files.every((file) => typeof file === "string")))
        ? (data as HostMessage)
        : null;
    case "theme":
      return hasKeys(data, ["version", "type", "mode"]) && (data.mode === "light" || data.mode === "dark") ? (data as HostMessage) : null;
    default:
      return null;
  }
}

/** The page message in data, or null: the check Prompting Time runs before it runs anything, which
 * the fake host runs too. */
export function readPageMessage(data: unknown): PageMessage | null {
  if (!isRecord(data) || data.version !== PROTOCOL_VERSION) return null;
  if (data.type === "ready") return hasKeys(data, ["version", "type"]) ? (data as PageMessage) : null;
  if (data.type !== "call" || !hasKeys(data, ["version", "type", "id", "action", "args"])) return null;
  const fits =
    Number.isSafeInteger(data.id) &&
    typeof data.action === "string" &&
    data.action !== "" &&
    Array.isArray(data.args) &&
    data.args.every((arg) => typeof arg === "string");
  return fits ? (data as PageMessage) : null;
}
