// Golem's side of what its page calls through Prompting Time (page protocol 2, whose messages,
// limits, link, and fake host come from solid-ditto/plugin-page), and the types of what the
// providers and settings actions print, which crates/golem/src/page_types.rs doesn't generate.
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
//   chat-list [--query <text>] [--before <cursor>]
//                              a page of chats, newest activity first, for the chat's history
//   chat-new [--ai <ai>]       starts a chat with the agent the settings choose, or on <ai>
//   chat-read --item <chat id> one chat: its choice, level, items, status, queue, and hill climbs
//   chat-choices <ai> [--refresh], chat-choose --item <id> <choice JSON>
//                              the models the picker offers, and the chat's choice of them
//   chat-level* --item <id> full, save-settings --item <id> '{"chat_level":"ask"}'
//                              switches how the chat's agent runs, from its next message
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
