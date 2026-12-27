import { invoke } from "@tauri-apps/api/core";

/*
 * WP-0366 Options > Diagnostics > Agent seats (VV-0366-POLICY-005, 019; VV-0366-TD-007, TD-021): the types of the four
 * main-window commands of the contract's interface.window_commands, their invoke wrappers, the screen words of
 * interface.options and the error sentences of interface.window_commands.errors, word for word. No type holds a key or a hash.
 */

export type SeatRecordState = "ok" | "missing" | "unreadable";
export type SeatRow = {
  seat: string;
  enabled: boolean;
  created_at_ms: number;
  seat_file: string;
  last_call_at_ms: number | null;
  calls_last_minute: number;
};
export type SeatsStatus = {
  record_state: SeatRecordState;
  safe_mode: boolean;
  max_seats: number;
  max_enabled: number;
  next_name: string | null;
  seats: SeatRow[];
};
export type SeatAction = "made" | "enabled" | "disabled" | "new_key";
export type SeatDone = { action: SeatAction; seat: string; enabled: boolean; seat_file: string };
export type SeatChange = { status: SeatsStatus; done: SeatDone };
export type SeatErrorCode =
  | "safe_mode"
  | "bad_name"
  | "name_taken"
  | "too_many_seats"
  | "too_many_enabled"
  | "unknown_seat"
  | "record_unreadable"
  | "write_failed"
  | "seat_not_made"
  | "key_not_saved";
/** A refused or failed window command: {code, message} from the backend; code null when the answer had no known code. */
export type SeatFailure = { code: SeatErrorCode | null; message: string };

/** The panel reads agent_seats_status this often while it is mounted, and once after every change. */
export const AGENT_SEATS_POLL_MS = 5_000;

export const readSeatsStatus = () => invoke<SeatsStatus>("agent_seats_status");
export const makeSeat = (seat: string) => invoke<SeatChange>("agent_seat_make", { seat });
export const setSeatEnabled = (seat: string, enabled: boolean) => invoke<SeatChange>("agent_seat_set_enabled", { seat, enabled });
export const newSeatKey = (seat: string) => invoke<SeatChange>("agent_seat_new_key", { seat });

/* WP-0366 interface.options with WP-0373 interface.seat_intro. */
export const SEAT_WORDS = {
  heading: "Agent seats",
  intro: "A seat is one agent's own key. It can look things up, add sources, set site pacing, track searches and review its captures. With live access enabled, it can read public pages and save pictures to books.",
  help_line: "Options > User manual > For agents: words, quick start tells more.",
  help_button_label: "Help for agent seats",
  empty: "No seats yet. Make one, then tell the agent's vv which seat to use.",
  name_label: "Seat name",
  make_button: "Make a seat",
  made: "Made {seat}. Its seat file is {seat_file}. The key is in that file and is never shown here; vv reads it from there.",
  made_disabled: "Made {seat}, disabled because 3 seats are enabled. Its seat file is {seat_file}.",
  row_enabled: "Enabled",
  row_disabled: "Disabled",
  row_made: "Made {date}",
  row_file: "Seat file: {seat_file}",
  row_last_call: "Last call {time}",
  row_no_call: "No call since VoxVulgi started",
  row_calls_minute: "{n} calls in the last minute",
  enable_button: "Enable",
  disable_button: "Disable",
  new_key_button: "New key",
  new_key_confirm: "The old key stops working at once.",
  new_key_confirm_yes: "Make a new key",
  new_key_confirm_no: "Keep the old key",
  new_key_done: "{seat} has a new key in its seat file. The old key stopped working.",
  enabled_done: "{seat} is enabled.",
  disabled_done: "{seat} is disabled; its key is refused until you enable it again.",
  limits_line: "At most 4 seats, 3 of them enabled. Each seat may make 2 calls a second and 60 a minute.",
  refused_prefix: "Refused: ",
  note_four_seats: "4 seats exist, the most VoxVulgi keeps; Make a seat is off. Seats are not deleted; disable one you no longer use.",
  note_three_enabled: "3 seats are enabled, the most at once; Enable is off until you disable one.",
  note_safe_mode: "Seat changes need normal mode. Seats can still read Sourcebook in Safe Mode.",
  note_unreadable: "VoxVulgi could not read its seat list, so every seat key is refused and seats cannot be changed. The list is config/agent_seats.json in VoxVulgi's data folder; move that file aside, then this section starts a new list (no restart needed).",
} as const;

/* Error sentences: interface.window_commands.errors, word for word, in the backend's check order. */
export const SEAT_ERRORS: Record<SeatErrorCode, string> = {
  safe_mode: "Seat changes need normal mode. Seats can still read Sourcebook in Safe Mode.",
  bad_name: "A seat name starts with a lowercase letter and has 2 to 31 lowercase letters, digits or hyphens.",
  name_taken: "A seat with this name exists.",
  too_many_seats: "4 seats exist and VoxVulgi keeps at most 4. Seats are not deleted; disable one you no longer use.",
  too_many_enabled: "3 seats are enabled and at most 3 may be. Disable one first.",
  unknown_seat: "This seat is not known; reload the list.",
  record_unreadable: "VoxVulgi could not read its seat list, so every seat key is refused and seats cannot be changed. The list is config/agent_seats.json in VoxVulgi's data folder; move that file aside, then this section starts a new list (no restart needed).",
  write_failed: "VoxVulgi could not save this change; nothing changed.",
  seat_not_made: "The seat list could not be saved, so the seat was not made; its unused seat file is left in place and is never accepted.",
  key_not_saved: "The new key could not be saved, so this seat's key no longer works; press New key again.",
};

const isSeatErrorCode = (code: unknown): code is SeatErrorCode => typeof code === "string" && Object.prototype.hasOwnProperty.call(SEAT_ERRORS, code);

/** The {code, message} of a rejected invoke; a known code always shows its contract sentence. */
export function toSeatFailure(error: unknown): SeatFailure {
  if (error && typeof error === "object") {
    const { code, message } = error as { code?: unknown; message?: unknown };
    if (isSeatErrorCode(code)) return { code, message: SEAT_ERRORS[code] };
    if (typeof message === "string" && message) return { code: null, message };
  }
  return { code: null, message: typeof error === "string" && error ? error : String(error) };
}

/** Fills {placeholders} of a word template. */
export function fillWords(template: string, values: Record<string, string | number>): string {
  return template.replace(/\{([a-z_]+)\}/g, (whole, name: string) => (name in values ? String(values[name]) : whole));
}

const pad = (value: number) => String(value).padStart(2, "0");
/** YYYY-MM-DD in local time, no locale formatter. */
export function seatDayText(ms: number): string {
  const date = new Date(ms);
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}
/** HH:MM:SS in local time, no locale formatter. */
export function seatTimeText(ms: number): string {
  const date = new Date(ms);
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

/** The seat file path as a plain path: without the \\?\ prefix (\\?\UNC\server\share becomes \\server\share). */
export function plainSeatPath(path: string): string {
  if (path.startsWith("\\\\?\\UNC\\")) return `\\\\${path.slice(8)}`;
  return path.startsWith("\\\\?\\") ? path.slice(4) : path;
}

/** The status-line sentence of a finished change (interface.options made, made_disabled, enabled_done, disabled_done, new_key_done). */
export function doneSentence(done: SeatDone): string {
  const values = { seat: done.seat, seat_file: plainSeatPath(done.seat_file) };
  switch (done.action) {
    case "made": return fillWords(done.enabled ? SEAT_WORDS.made : SEAT_WORDS.made_disabled, values);
    case "enabled": return fillWords(SEAT_WORDS.enabled_done, values);
    case "disabled": return fillWords(SEAT_WORDS.disabled_done, values);
    case "new_key": return fillWords(SEAT_WORDS.new_key_done, values);
  }
}
