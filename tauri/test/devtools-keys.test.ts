import { afterEach, expect, test } from "bun:test";
// @ts-expect-error: plain JS, so shell.rs can inject it as it is
import devtoolsKeys from "../src-tauri/src/devtools_keys.js";

// The script shell.rs injects into the page
const install = devtoolsKeys as (mac: boolean) => void;

type Internals = { __TAURI_INTERNALS__: { invoke: (command: string) => Promise<void> } };
const added: [string, EventListenerOrEventListenerObject, AddEventListenerOptions | boolean][] = [];
afterEach(() => {
  for (const [type, fn, options] of added.splice(0)) window.removeEventListener(type, fn, options);
});

function setup(mac: boolean) {
  const toggles: string[] = [];
  (window as unknown as Internals).__TAURI_INTERNALS__.invoke = (command) => {
    toggles.push(command);
    return Promise.resolve();
  };
  // Record what it adds, so each test takes its listener away again
  const own = Object.getOwnPropertyDescriptor(window, "addEventListener");
  const add = window.addEventListener.bind(window);
  window.addEventListener = ((type: string, fn: EventListener, options: boolean) => {
    added.push([type, fn, options]);
    add(type, fn, options);
  }) as typeof window.addEventListener;
  try {
    install(mac);
  } finally {
    if (own) Object.defineProperty(window, "addEventListener", own);
    else delete (window as { addEventListener?: unknown }).addEventListener;
  }
  return toggles;
}

const press = (init: KeyboardEventInit) => {
  const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  window.dispatchEvent(event);
  return event;
};

test("F12 toggles the devtools", () => {
  const toggles = setup(false);
  press({ key: "F12", code: "F12" });
  expect(toggles).toEqual(["plugin:webview|internal_toggle_devtools"]);
});

test("a listening key picker takes F12, focused or not", () => {
  const toggles = setup(true);
  const picker = document.createElement("button");
  picker.setAttribute("data-key-capture", "");
  document.body.append(picker);
  press({ key: "F12", code: "F12" });
  expect(toggles).toEqual([]);
  picker.remove();
  press({ key: "F12", code: "F12" });
  expect(toggles).toHaveLength(1);
});

test("Ctrl+Shift+I toggles on macOS only, where the runtime does not bind it", () => {
  const off = setup(false);
  press({ key: "I", code: "KeyI", ctrlKey: true, shiftKey: true });
  expect(off).toEqual([]);
  const on = setup(true);
  press({ key: "I", code: "KeyI", ctrlKey: true, shiftKey: true });
  expect(on).toHaveLength(1);
});

test("on macOS Cmd+Alt+I goes no further than the View menu's own binding", () => {
  setup(true);
  const later: string[] = [];
  const listener = (event: Event) => later.push((event as KeyboardEvent).code);
  window.addEventListener("keydown", listener, true);
  added.push(["keydown", listener, true]);
  press({ key: "i", code: "KeyI", metaKey: true, altKey: true });
  expect(later).toEqual([]);
});
