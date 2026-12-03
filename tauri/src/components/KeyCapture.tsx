import { createSignal, onCleanup } from "solid-js";
import { heldLabel, keyFromPress, keyLabel } from "../lib/bookmarkKey";

// A key picker: shows the key, and once clicked takes the next key pressed,
// with any of Ctrl, Alt and Shift held. Escape, clicking anywhere or leaving
// the window keeps the key as it was. While it listens it takes every key,
// F12 included (the devtools script in shell.rs steps aside while an element
// carries `data-key-capture`).
//
// Keys are heard on the window, not the button: WebKit doesn't focus a button
// that's clicked, so on macOS the button itself never gets a key.

export default function KeyCapture(props: {
  value: string;
  onChange: (key: string) => void;
  mac: boolean;
  class?: string;
  "aria-label"?: string;
}) {
  let button: HTMLButtonElement | undefined;
  const [listening, setListening] = createSignal(false);
  // The modifiers held so far, as the box shows them
  const [held, setHeld] = createSignal<string | null>(null);

  // The key just picked, whose release must not reach the button: a Space
  // coming up would click it and start listening again
  let picked: string | null = null;

  const showHeld = (e: KeyboardEvent) =>
    setHeld(e.ctrlKey || e.altKey || e.shiftKey ? heldLabel(e, props.mac) : null);

  const onKey = (e: KeyboardEvent) => {
    if (!listening()) {
      if (e.type === "keyup" && e.code === picked) {
        e.preventDefault();
        picked = null;
        detach();
      }
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    if (e.type === "keydown" && e.code === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey) {
      stop();
      return;
    }
    // Windows sends Print Screen only as it comes up
    if (e.type === "keyup" && e.code !== "PrintScreen") {
      showHeld(e);
      return;
    }
    const key = keyFromPress(e);
    if (!key) {
      showHeld(e);
      return;
    }
    picked = e.type === "keydown" ? e.code : null;
    stop(picked !== null);
    if (key !== props.value) props.onChange(key);
  };

  // A press anywhere but the button, whose own click stops it
  const onPointer = (e: PointerEvent) => {
    if (!button?.contains(e.target as Node)) stop();
  };
  const onLeave = () => stop();

  const attach = () => {
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("keyup", onKey, true);
    window.addEventListener("pointerdown", onPointer, true);
    window.addEventListener("blur", onLeave);
  };
  const detach = () => {
    window.removeEventListener("keydown", onKey, true);
    window.removeEventListener("keyup", onKey, true);
    window.removeEventListener("pointerdown", onPointer, true);
    window.removeEventListener("blur", onLeave);
  };

  const start = () => {
    detach();
    picked = null;
    setListening(true);
    attach();
    // For the focus ring and screen readers; WebKit leaves a clicked button unfocused
    button?.focus();
  };

  /** `waitForRelease` keeps hearing keys until the picked key comes up. */
  const stop = (waitForRelease = false) => {
    setListening(false);
    setHeld(null);
    if (!waitForRelease) detach();
  };

  onCleanup(detach);

  return (
    <button
      ref={(el) => (button = el)}
      type="button"
      aria-label={props["aria-label"]}
      aria-pressed={listening() ? "true" : "false"}
      data-key-capture={listening() ? "" : undefined}
      title={listening() ? "Press a key, or Escape to keep the current one" : "Click to change"}
      onClick={() => (listening() ? stop() : start())}
      class={[
        "select bg-none! px-3! text-center whitespace-nowrap",
        listening() && "border-lol-gold! text-lol-gold-light! animate-pulse",
        props.class,
      ]}
    >
      {listening() ? (held() ?? "Press a key…") : keyLabel(props.value, props.mac)}
    </button>
  );
}
