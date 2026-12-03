import bookmarkKeys from "./bookmark-keys.json";

// The bookmark key as Settings stores it: any of Ctrl, Alt and Shift, then one
// key named by KeyboardEvent.code, joined by "+" ("F9", "Ctrl+Shift+KeyB").
// bookmark-keys.json lists the keys it takes; the Rust side reads the same
// list (src-tauri/src/recording/bookmark_key.rs).

const KEYS = new Set(Object.keys(bookmarkKeys));
const MODIFIERS = ["Ctrl", "Alt", "Shift"] as const;
type Modifier = (typeof MODIFIERS)[number];

interface Parsed {
  modifiers: Modifier[];
  code: string;
}

function parse(stored: string): Parsed | null {
  const parts = stored.split("+");
  const code = parts.pop()!;
  if (!KEYS.has(code)) return null;
  const modifiers: Modifier[] = [];
  for (const part of parts) {
    if (!MODIFIERS.includes(part as Modifier) || modifiers.includes(part as Modifier)) return null;
    modifiers.push(part as Modifier);
  }
  return { modifiers, code };
}

export const isBookmarkKey = (stored: string) => parse(stored) !== null;

/** The modifiers held, in the order Settings stores them. */
function held(e: Pick<KeyboardEvent, "ctrlKey" | "altKey" | "shiftKey">): Modifier[] {
  return MODIFIERS.filter((m) => (m === "Ctrl" ? e.ctrlKey : m === "Alt" ? e.altKey : e.shiftKey));
}

export type KeyPress = Pick<KeyboardEvent, "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">;

/**
 * The bookmark key a press picks, or null for one it can't: a modifier on its
 * own, a key off the list, or anything with Cmd or the Windows key held.
 */
export function keyFromPress(e: KeyPress): string | null {
  if (e.metaKey || !KEYS.has(e.code)) return null;
  return [...held(e), e.code].join("+");
}

/** What the picker shows while only modifiers are down, e.g. "Ctrl + Shift + …". */
export function heldLabel(e: KeyPress, mac: boolean): string {
  return [...held(e).map((m) => modifierLabel(m, mac)), "…"].join(" + ");
}

const modifierLabel = (m: Modifier, mac: boolean) => (m === "Alt" && mac ? "Option" : m);

const NAMED: Record<string, string> = {
  Backquote: "`",
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Comma: ",",
  Period: ".",
  Slash: "/",
  NumpadAdd: "Num +",
  NumpadSubtract: "Num -",
  NumpadMultiply: "Num *",
  NumpadDivide: "Num /",
  NumpadDecimal: "Num .",
  NumpadEnter: "Num Enter",
  NumpadEqual: "Num =",
  ArrowUp: "↑",
  ArrowDown: "↓",
  ArrowLeft: "←",
  ArrowRight: "→",
  PageUp: "Page Up",
  PageDown: "Page Down",
  ScrollLock: "Scroll Lock",
  PrintScreen: "Print Screen",
};

function codeLabel(code: string): string {
  if (code in NAMED) return NAMED[code];
  const m = /^(?:Key|Digit)(.)$/.exec(code);
  if (m) return m[1];
  const num = /^Numpad(\d)$/.exec(code);
  if (num) return `Num ${num[1]}`;
  return code;
}

/** The key as people read it: "F9", "Ctrl + Shift + B", "Option + `" on a Mac. */
export function keyLabel(stored: string, mac: boolean): string {
  const key = parse(stored);
  if (!key) return stored;
  return [...key.modifiers.map((m) => modifierLabel(m, mac)), codeLabel(key.code)].join(" + ");
}

/**
 * Whether the key types a character on its own: a letter, digit, symbol or
 * space without Ctrl or Alt, which also comes up whenever it's typed in chat.
 */
export function keyTypes(stored: string): boolean {
  const key = parse(stored);
  if (!key || key.modifiers.some((m) => m !== "Shift")) return false;
  return (
    /^(Key.|Digit.|Numpad\d)$/.test(key.code) ||
    key.code === "Space" ||
    (key.code in NAMED && !/^(Arrow|Page|ScrollLock|PrintScreen|NumpadEnter)/.test(key.code))
  );
}
