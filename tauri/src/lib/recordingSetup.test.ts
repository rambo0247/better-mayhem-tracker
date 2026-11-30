import { describe, expect, test } from "bun:test";
import type { Capabilities } from "../bindings";
import { RECORDING_DEFAULTS } from "../pages/settings-model";
import { setupReason } from "./recordingSetup";

const MAC: Capabilities = {
  screen: "granted",
  microphone: "granted",
  keyboard: "granted",
  desktopAudio: true,
  desktopAudioReason: null,
  supported: true,
  unsupportedReason: null,
};
const WINDOWS: Capabilities = { ...MAC, screen: "notNeeded", keyboard: "notNeeded" };
const ON = { ...RECORDING_DEFAULTS, enabled: true };

describe("setupReason", () => {
  test("introduces recording once, wherever it can run", () => {
    expect(setupReason({ seen: false, settings: RECORDING_DEFAULTS, caps: MAC })).toBe("intro");
    expect(setupReason({ seen: false, settings: RECORDING_DEFAULTS, caps: WINDOWS })).toBe("intro");
    expect(setupReason({ seen: true, settings: RECORDING_DEFAULTS, caps: MAC })).toBeNull();
    expect(
      setupReason({ seen: false, settings: ON, caps: { ...MAC, supported: false } }),
    ).toBeNull();
  });

  test("comes back while recording is on and can't record", () => {
    for (const screen of ["lost", "denied", "needsRestart", "notDetermined"] as const) {
      expect(setupReason({ seen: true, settings: ON, caps: { ...MAC, screen } })).toBe("attention");
    }
    // Recording off: nothing is being missed
    expect(
      setupReason({ seen: true, settings: RECORDING_DEFAULTS, caps: { ...MAC, screen: "lost" } }),
    ).toBeNull();
    expect(setupReason({ seen: true, settings: ON, caps: MAC })).toBeNull();
    expect(setupReason({ seen: true, settings: ON, caps: WINDOWS })).toBeNull();
  });

  test("an optional part brings it back only when it was on and lost", () => {
    const mic = { ...ON, micAudio: { ...ON.micAudio, enabled: true } };
    expect(setupReason({ seen: true, settings: mic, caps: { ...MAC, microphone: "lost" } })).toBe(
      "attention",
    );
    expect(
      setupReason({ seen: true, settings: ON, caps: { ...MAC, microphone: "lost" } }),
    ).toBeNull();
    // A microphone blocked in Windows privacy settings
    expect(
      setupReason({ seen: true, settings: mic, caps: { ...WINDOWS, microphone: "denied" } }),
    ).toBe("attention");
    const hotkey = { ...ON, bookmarkHotkey: true };
    expect(setupReason({ seen: true, settings: hotkey, caps: { ...MAC, keyboard: "lost" } })).toBe(
      "attention",
    );
    // Never allowed: the key still works outside fullscreen, so no nagging
    expect(
      setupReason({ seen: true, settings: hotkey, caps: { ...MAC, keyboard: "notDetermined" } }),
    ).toBeNull();
  });
});
