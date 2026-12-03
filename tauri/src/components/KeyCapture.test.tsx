import { afterEach, expect, test } from "bun:test";
import { createSignal } from "solid-js";
import { mount, settle } from "../../test/render";
import KeyCapture from "./KeyCapture";

let view: ReturnType<typeof mount> | undefined;
afterEach(() => {
  view?.dispose();
  view = undefined;
  document.body.innerHTML = "";
});

function setup(initial = "F9") {
  const [value, setValue] = createSignal(initial);
  const picked: string[] = [];
  view = mount(() => (
    <KeyCapture
      value={value()}
      mac={false}
      aria-label="Bookmark key"
      onChange={(key) => {
        picked.push(key);
        setValue(key);
      }}
    />
  ));
  const button = view.container.querySelector("button")!;
  return { button, picked };
}

const send = async (
  el: Element,
  type: "keydown" | "keyup",
  code: string,
  mods: KeyboardEventInit = {},
) => {
  const event = new KeyboardEvent(type, { code, bubbles: true, cancelable: true, ...mods });
  el.dispatchEvent(event);
  await settle();
  return event;
};

const click = async (el: HTMLElement) => {
  el.click();
  await settle();
};

test("shows the key, then takes the next one pressed", async () => {
  const { button, picked } = setup();
  expect(button.textContent).toBe("F9");
  await click(button);
  expect(button.textContent).toBe("Press a key…");
  expect(button.hasAttribute("data-key-capture")).toBe(true);
  const press = await send(button, "keydown", "KeyB");
  expect(press.defaultPrevented).toBe(true);
  expect(picked).toEqual(["KeyB"]);
  expect(button.textContent).toBe("B");
  expect(button.hasAttribute("data-key-capture")).toBe(false);
});

test("modifiers show as they're held, and go with the key", async () => {
  const { button, picked } = setup();
  await click(button);
  await send(button, "keydown", "ControlLeft", { ctrlKey: true });
  expect(button.textContent).toBe("Ctrl + …");
  await send(button, "keydown", "ShiftLeft", { ctrlKey: true, shiftKey: true });
  expect(button.textContent).toBe("Ctrl + Shift + …");
  await send(button, "keyup", "ShiftLeft", { ctrlKey: true });
  expect(button.textContent).toBe("Ctrl + …");
  await send(button, "keydown", "KeyM", { ctrlKey: true });
  expect(picked).toEqual(["Ctrl+KeyM"]);
  expect(button.textContent).toBe("Ctrl + M");
});

test("Escape, clicking again or leaving keeps the key", async () => {
  const { button, picked } = setup();
  await click(button);
  await send(button, "keydown", "Escape");
  expect(button.textContent).toBe("F9");
  await click(button);
  await click(button);
  expect(button.textContent).toBe("F9");
  await click(button);
  button.dispatchEvent(new FocusEvent("blur"));
  await settle();
  expect(button.textContent).toBe("F9");
  expect(picked).toEqual([]);
});

test("picking Space doesn't let its release click the picker open again", async () => {
  const { button, picked } = setup();
  await click(button);
  await send(button, "keydown", "Space");
  const release = await send(button, "keyup", "Space");
  expect(release.defaultPrevented).toBe(true);
  expect(picked).toEqual(["Space"]);
  expect(button.textContent).toBe("Space");
});

test("keys off the list and Cmd chords are passed over", async () => {
  const { button, picked } = setup();
  await click(button);
  await send(button, "keydown", "MetaLeft", { metaKey: true });
  await send(button, "keydown", "KeyB", { metaKey: true });
  await send(button, "keydown", "IntlRo");
  expect(picked).toEqual([]);
  expect(button.textContent).toBe("Press a key…");
});

test("pressing the key it already has changes nothing", async () => {
  const { button, picked } = setup();
  await click(button);
  await send(button, "keydown", "F9");
  expect(picked).toEqual([]);
  expect(button.textContent).toBe("F9");
});
