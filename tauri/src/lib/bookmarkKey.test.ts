import { expect, test } from "bun:test";
import bookmarkKeys from "./bookmark-keys.json";
import { heldLabel, isBookmarkKey, keyFromPress, keyLabel, keyTypes } from "./bookmarkKey";

const press = (
  code: string,
  mods: Partial<Record<"ctrl" | "alt" | "shift" | "meta", boolean>> = {},
) => ({
  code,
  ctrlKey: mods.ctrl ?? false,
  altKey: mods.alt ?? false,
  shiftKey: mods.shift ?? false,
  metaKey: mods.meta ?? false,
});

test("a press picks the key with its modifiers in a fixed order", () => {
  expect(keyFromPress(press("F9"))).toBe("F9");
  expect(keyFromPress(press("KeyB", { shift: true, ctrl: true }))).toBe("Ctrl+Shift+KeyB");
  expect(keyFromPress(press("Digit4", { alt: true }))).toBe("Alt+Digit4");
});

test("a modifier alone, an unlisted key or Cmd held picks nothing", () => {
  expect(keyFromPress(press("ShiftLeft", { shift: true }))).toBeNull();
  expect(keyFromPress(press("ControlLeft", { ctrl: true }))).toBeNull();
  expect(keyFromPress(press("Escape"))).toBeNull();
  expect(keyFromPress(press("KeyB", { meta: true }))).toBeNull();
});

test("only what a press could pick is a bookmark key", () => {
  for (const code of Object.keys(bookmarkKeys)) expect(isBookmarkKey(code)).toBe(true);
  expect(isBookmarkKey("Ctrl+Alt+Shift+KeyQ")).toBe(true);
  for (const bad of ["", "Ctrl", "Ctrl+", "KeyB+Ctrl", "Ctrl+Ctrl+KeyB", "Meta+KeyB", "b", "F99"])
    expect(isBookmarkKey(bad)).toBe(false);
});

test("keys read as they're printed on the keyboard", () => {
  expect(keyLabel("F9", false)).toBe("F9");
  expect(keyLabel("Ctrl+Shift+KeyB", false)).toBe("Ctrl + Shift + B");
  expect(keyLabel("Alt+Backquote", true)).toBe("Option + `");
  expect(keyLabel("Alt+Backquote", false)).toBe("Alt + `");
  expect(keyLabel("Numpad7", false)).toBe("Num 7");
  expect(keyLabel("NumpadAdd", false)).toBe("Num +");
  expect(keyLabel("ArrowUp", false)).toBe("↑");
  expect(keyLabel("PageDown", false)).toBe("Page Down");
  expect(keyLabel("Digit0", false)).toBe("0");
});

test("held modifiers show while the picker waits for the key", () => {
  expect(heldLabel(press("ControlLeft", { ctrl: true, alt: true }), true)).toBe(
    "Ctrl + Option + …",
  );
});

test("a key that types on its own is flagged; one held with Ctrl or Alt isn't", () => {
  for (const typing of ["KeyB", "Shift+KeyB", "Digit3", "Numpad3", "Space", "Backquote", "Slash"])
    expect(keyTypes(typing)).toBe(true);
  for (const quiet of [
    "F9",
    "Ctrl+KeyB",
    "Alt+Digit3",
    "ArrowUp",
    "PageUp",
    "Home",
    "NumpadEnter",
    "Pause",
  ])
    expect(keyTypes(quiet)).toBe(false);
});
