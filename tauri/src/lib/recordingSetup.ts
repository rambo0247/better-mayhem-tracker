import type { Capabilities, PermissionState } from "../bindings";
import type { RecordingSettings } from "../pages/settings-model";

/** Set once the recording setup dialog has been seen and closed. */
export const SETUP_SEEN = "recording_setup_seen";

export type SetupReason = "intro" | "attention";

const NOT_ALLOWED: PermissionState[] = ["denied", "lost", "needsRestart"];

/**
 * Why the recording setup dialog opens at launch, if it does: once to
 * introduce recording, then whenever recording is on but a grant it needs is
 * missing, so a game isn't silently left unrecorded. A grant the player
 * chose not to give for an optional part (the microphone, the bookmark key)
 * only brings it back once it was had and lost.
 */
export function setupReason(input: {
  seen: boolean;
  settings: RecordingSettings;
  caps: Capabilities;
}): SetupReason | null {
  const { seen, settings, caps } = input;
  if (!caps.supported) return null;
  if (!seen) return "intro";
  if (!settings.enabled) return null;
  if (caps.screen === "notDetermined" || NOT_ALLOWED.includes(caps.screen)) return "attention";
  if (settings.micAudio.enabled && NOT_ALLOWED.includes(caps.microphone)) return "attention";
  if (settings.bookmarkHotkey && caps.keyboard === "lost") return "attention";
  return null;
}
