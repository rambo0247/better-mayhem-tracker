import { createSignal, For, onSettled, Show } from "solid-js";
import type { Capabilities, MicDevice, PermissionState, RecordingStorage } from "../bindings";
import Select from "../components/Select";
import { FolderOpenIcon } from "../components/SettingsIcons";
import { api } from "../lib/api-shim";
import {
  RECORDING_DEFAULTS,
  RECORDING_SETTING,
  formatStorage,
  parseRecordingSettings,
  permissionView,
  type ClipEvents,
  type Keep,
  type PermissionTone,
  type Quality,
  type RecordingSettings,
} from "./settings-model";
import { Row, Section, Switch } from "./settings-parts";

const IS_MAC = api.platform === "darwin";

const KEEP_OPTIONS: { value: Keep; label: string }[] = [
  { value: "clips", label: "Clips only" },
  { value: "fullGame", label: "Full game only" },
  { value: "both", label: "Full game and clips" },
];

const QUALITY_OPTIONS: { value: Quality; label: string }[] = [
  { value: "p720At30", label: "720p · 30 fps" },
  { value: "p1080At60", label: "1080p · 60 fps" },
  { value: "nativeAt60", label: "Native · 60 fps" },
];

// The same colors the match history's multikill filters use
const CLIP_EVENTS: { key: keyof ClipEvents; label: string; color: string }[] = [
  { key: "doubleKill", label: "Double kill", color: "text-sky-400" },
  { key: "tripleKill", label: "Triple kill", color: "text-amber-400" },
  { key: "quadraKill", label: "Quadra kill", color: "text-purple-400" },
  { key: "pentaKill", label: "Penta kill", color: "text-red-400" },
  { key: "ace", label: "Ace", color: "text-lol-text-bright" },
  { key: "firstBlood", label: "First blood", color: "text-lol-text-bright" },
  { key: "killStreak", label: "Kill streak 5+", color: "text-lol-text-bright" },
  { key: "deaths", label: "My deaths", color: "text-lol-text-bright" },
  { key: "bookmarks", label: "Bookmarks", color: "text-lol-text-bright" },
];

// Function keys: no game action is bound to most of them by default
const HOTKEY_OPTIONS = Array.from({ length: 12 }, (_, i) => ({
  value: `F${i + 1}`,
  label: `F${i + 1}`,
}));

const TONE_DOT: Record<PermissionTone, string> = {
  ok: "bg-lol-win",
  warn: "bg-lol-gold",
  bad: "bg-lol-loss",
  muted: "bg-lol-text/50",
};

const NO_CAPS: Capabilities = {
  screen: "unsupported",
  microphone: "unsupported",
  appAudio: false,
  appAudioReason: null,
  supported: false,
  unsupportedReason: null,
};

// A grant's state under the setting that needs it, with the way to fix it
function PermissionLine(props: {
  state: PermissionState;
  what: "Screen Recording" | "Microphone";
  kind: "screen" | "microphone";
}) {
  const view = () => permissionView(props.state, props.what);
  return (
    <div
      class="mt-3 flex flex-wrap items-center gap-x-4 gap-y-2 rounded-md border border-lol-line bg-black/20 px-3 py-2 text-[13px]"
      data-permission={props.kind}
    >
      <span class="flex items-center gap-2 text-lol-text-bright">
        <span class={["h-1.5 w-1.5 shrink-0 rounded-full", TONE_DOT[view().tone]]} />
        {props.what}: {view().label}
      </span>
      <Show when={view().note}>
        <span class="min-w-0 flex-1 text-lol-text">{view().note}</span>
      </Show>
      <Show when={view().settings || view().restart}>
        <div class="ml-auto flex gap-2">
          <Show when={view().settings}>
            <button class="btn btn-sm" onClick={() => void api.openPermissionSettings(props.kind)}>
              {IS_MAC ? "Open System Settings" : "Open Windows Settings"}
            </button>
          </Show>
          <Show when={view().restart}>
            <button class="btn btn-sm" onClick={() => void api.restartApp()}>
              Restart app
            </button>
          </Show>
        </div>
      </Show>
    </div>
  );
}

// A whole number typed in place, saved when the field is left or Enter is
// pressed rather than on every keystroke
function NumberField(props: {
  value: number;
  min: number;
  max: number;
  unit: string;
  label: string;
  onCommit: (value: number) => void;
}) {
  const commit = (el: HTMLInputElement) => {
    const n = Math.round(Number(el.value));
    const next = Number.isFinite(n) ? Math.min(props.max, Math.max(props.min, n)) : props.value;
    el.value = String(next);
    if (next !== props.value) props.onCommit(next);
  };
  return (
    <label class="flex items-center gap-2 text-[13px] text-lol-text">
      <input
        type="number"
        min={props.min}
        max={props.max}
        value={props.value}
        aria-label={props.label}
        onBlur={(e) => commit(e.currentTarget)}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit(e.currentTarget);
        }}
        class="input w-[72px] px-2 text-right tabular-nums [appearance:textfield] [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none"
      />
      {props.unit}
    </label>
  );
}

function Volume(props: {
  value: number;
  disabled: boolean;
  label: string;
  onChange: (value: number) => void;
}) {
  return (
    <span class={["flex items-center gap-2", props.disabled && "opacity-40"]}>
      <input
        type="range"
        min={0}
        max={200}
        step={5}
        value={props.value}
        disabled={props.disabled}
        aria-label={`${props.label} volume`}
        onInput={(e) => props.onChange(Number(e.currentTarget.value))}
        class="w-28 accent-lol-gold"
      />
      <span class="font-num w-10 text-right text-[13px] text-lol-text-bright">{props.value}%</span>
    </span>
  );
}

export default function RecordingSection() {
  const [settings, setSettings] = createSignal<RecordingSettings>(RECORDING_DEFAULTS);
  const [caps, setCaps] = createSignal<Capabilities>(NO_CAPS);
  const [mics, setMics] = createSignal<MicDevice[]>([]);
  const [storage, setStorage] = createSignal<RecordingStorage | null>(null);

  const refreshCaps = () => void api.getRecordingCapabilities().then((c) => c && setCaps(c));
  const refreshStorage = () => void api.getRecordingStorage().then((s) => s && setStorage(s));

  onSettled(() => {
    void api.getSetting(RECORDING_SETTING).then((raw) => setSettings(parseRecordingSettings(raw)));
    refreshCaps();
    refreshStorage();
    void api.getMicDevices().then((list) => setMics(list ?? []));
    // Back from System Settings with a grant changed
    window.addEventListener("focus", refreshCaps);
    return () => window.removeEventListener("focus", refreshCaps);
  });

  let pending: ReturnType<typeof setTimeout> | undefined;
  const save = (next: RecordingSettings, delay = 0) => {
    setSettings(next);
    clearTimeout(pending);
    pending = setTimeout(() => {
      void api.setSetting(RECORDING_SETTING, JSON.stringify(next)).then(refreshStorage);
    }, delay);
  };
  const update = (patch: Partial<RecordingSettings>, delay = 0) =>
    save({ ...settings(), ...patch }, delay);

  const ask = async (kind: "screen" | "microphone") => {
    await api.requestRecordingPermission(kind);
    refreshCaps();
  };

  const toggleRecording = () => {
    const on = !settings().enabled;
    update({ enabled: on });
    if (on && !["granted", "notNeeded"].includes(caps().screen)) void ask("screen");
  };

  const toggleMic = () => {
    const on = !settings().micAudio.enabled;
    update({ micAudio: { ...settings().micAudio, enabled: on } });
    if (on && !["granted", "notNeeded"].includes(caps().microphone)) void ask("microphone");
  };

  const chooseFolder = async () => {
    const picked = await api.chooseRecordingFolder();
    if (picked) update({ folder: picked });
  };

  const unsupported = () => !caps().supported;
  const appAudioOff = () => !caps().appAudio;
  const usedShare = () => {
    const used = storage()?.usedBytes ?? 0;
    return Math.min(1, used / (settings().maxStorageGb * 1e9));
  };
  const micOptions = () => [
    { value: "", label: "System default" },
    ...mics().map((m) => ({ value: m.id, label: m.isDefault ? `${m.name} (default)` : m.name })),
  ];

  return (
    <Section id="recording">
      <Row
        title="Record games"
        description="Records the League game window, and nothing else on screen, while you play, then keeps what you choose below when the game ends. Uses your computer's own video encoder."
        control={
          <Switch
            label="Record games"
            checked={settings().enabled}
            onChange={toggleRecording}
            unavailable={unsupported()}
            disabled={unsupported()}
            lockedNote={caps().unsupportedReason ?? "Recording isn't available on this computer"}
            shortNote={unsupported() ? "Not available" : undefined}
          />
        }
      >
        <Show when={unsupported() && caps().unsupportedReason}>
          {(reason) => <p class="mt-2 text-[13px] text-lol-text">{reason()}</p>}
        </Show>
        <Show when={IS_MAC && !unsupported()}>
          <PermissionLine state={caps().screen} what="Screen Recording" kind="screen" />
        </Show>
      </Row>

      <Row
        title="What to keep"
        description="The whole game is always recorded while you play. When it ends, this decides what stays: clips of the moments below, the full recording, or both."
        control={
          <Select
            class="w-[188px]"
            aria-label="What to keep"
            value={settings().keep}
            options={KEEP_OPTIONS}
            onChange={(keep) => update({ keep })}
          />
        }
      />

      <Row
        title="Moments to clip"
        description="Each of these you or the game produces gets its own clip. A multikill's clip starts at its first kill, and moments close together share one clip."
      >
        <div class="mt-3 flex flex-wrap gap-2">
          <For each={CLIP_EVENTS}>
            {(event) => {
              const on = () => settings().clipEvents[event.key];
              return (
                <button
                  type="button"
                  aria-pressed={on() ? "true" : "false"}
                  onClick={() =>
                    update({ clipEvents: { ...settings().clipEvents, [event.key]: !on() } })
                  }
                  class={[
                    "font-display rounded-[3px] border px-3 py-1.5 text-[12px] font-bold uppercase tracking-[0.06em] transition-colors",
                    on()
                      ? [event.color, "border-lol-gold/60 bg-lol-gold/10"]
                      : "border-lol-border text-lol-text/70 hover:border-lol-gold/50",
                  ]}
                >
                  {event.label}
                </button>
              );
            }}
          </For>
        </div>
        <div class="mt-3 flex items-center justify-between gap-6 rounded-lg border border-lol-line bg-black/15 px-4 py-2.5">
          <span class="text-[14px] text-lol-text-bright">Also clip allies' multikills</span>
          <Switch
            label="Also clip allies' multikills"
            checked={settings().allyMultikills}
            onChange={() => update({ allyMultikills: !settings().allyMultikills })}
          />
        </div>
      </Row>

      <Row
        title="Clip length"
        description="How much of the game each clip keeps before and after its moment."
        control={
          <>
            <NumberField
              label="Seconds before"
              unit="s before"
              min={0}
              max={60}
              value={settings().secondsBefore}
              onCommit={(secondsBefore) => update({ secondsBefore })}
            />
            <NumberField
              label="Seconds after"
              unit="s after"
              min={0}
              max={60}
              value={settings().secondsAfter}
              onCommit={(secondsAfter) => update({ secondsAfter })}
            />
          </>
        }
      />

      <Row
        title="Quality"
        description="Native records at the game window's own size. Higher settings make bigger files."
        control={
          <Select
            class="w-[168px]"
            aria-label="Quality"
            value={settings().quality}
            options={QUALITY_OPTIONS}
            onChange={(quality) => update({ quality })}
          />
        }
      />

      <Row
        title="Game audio"
        description={
          appAudioOff()
            ? (caps().appAudioReason ?? "Not available on this computer")
            : "League's own sound. Music and other apps are never recorded."
        }
        control={
          <>
            <Volume
              label="Game audio"
              value={settings().gameAudio.volume}
              disabled={!settings().gameAudio.enabled || appAudioOff()}
              onChange={(volume) => update({ gameAudio: { ...settings().gameAudio, volume } }, 300)}
            />
            <Switch
              label="Game audio"
              checked={settings().gameAudio.enabled && !appAudioOff()}
              disabled={appAudioOff()}
              unavailable={appAudioOff()}
              lockedNote={caps().appAudioReason ?? undefined}
              onChange={() =>
                update({
                  gameAudio: { ...settings().gameAudio, enabled: !settings().gameAudio.enabled },
                })
              }
            />
          </>
        }
      />

      <Row
        title="Discord voice chat"
        description={
          appAudioOff()
            ? (caps().appAudioReason ?? "Not available on this computer")
            : "What you hear in Discord. This records other people's voices, so check they're fine with it. If Discord opens mid-game, it's picked up from then."
        }
        control={
          <>
            <Volume
              label="Discord"
              value={settings().discordAudio.volume}
              disabled={!settings().discordAudio.enabled || appAudioOff()}
              onChange={(volume) =>
                update({ discordAudio: { ...settings().discordAudio, volume } }, 300)
              }
            />
            <Switch
              label="Discord voice chat"
              checked={settings().discordAudio.enabled && !appAudioOff()}
              disabled={appAudioOff()}
              unavailable={appAudioOff()}
              lockedNote={caps().appAudioReason ?? undefined}
              onChange={() =>
                update({
                  discordAudio: {
                    ...settings().discordAudio,
                    enabled: !settings().discordAudio.enabled,
                  },
                })
              }
            />
          </>
        }
      />

      <Row
        title="Microphone"
        description="Your own voice, from the microphone below."
        control={
          <>
            <Volume
              label="Microphone"
              value={settings().micAudio.volume}
              disabled={!settings().micAudio.enabled}
              onChange={(volume) => update({ micAudio: { ...settings().micAudio, volume } }, 300)}
            />
            <Switch label="Microphone" checked={settings().micAudio.enabled} onChange={toggleMic} />
          </>
        }
      >
        <div class="mt-3 flex items-center gap-3">
          <span class="text-[13px] text-lol-text">Device</span>
          <Select
            class="w-[280px]"
            aria-label="Microphone device"
            value={settings().micDevice ?? ""}
            options={micOptions()}
            onChange={(id) => update({ micDevice: id || null })}
          />
        </div>
        <Show when={settings().micAudio.enabled && !unsupported()}>
          <PermissionLine state={caps().microphone} what="Microphone" kind="microphone" />
        </Show>
      </Row>

      <Row
        title="Bookmark hotkey"
        description="Press it during a game to mark the moment. The mark shows on the game's timeline, and gets a clip of its own while Bookmarks is picked above."
        control={
          <>
            <Select
              class={settings().bookmarkHotkey ? "w-[88px]" : "w-[88px] opacity-40"}
              aria-label="Bookmark key"
              value={settings().hotkey}
              options={HOTKEY_OPTIONS}
              onChange={(hotkey) => update({ hotkey })}
            />
            <Switch
              label="Bookmark hotkey"
              checked={settings().bookmarkHotkey}
              onChange={() => update({ bookmarkHotkey: !settings().bookmarkHotkey })}
            />
          </>
        }
      />

      <Row
        title="Recordings folder"
        description={storage()?.folder ?? ""}
        control={
          <>
            <button class="btn" onClick={() => void chooseFolder()}>
              Change…
            </button>
            <Show when={settings().folder}>
              <button class="btn" onClick={() => update({ folder: null })}>
                Use default
              </button>
            </Show>
            <button class="btn" onClick={() => void api.openRecordingFolder()}>
              <FolderOpenIcon class="h-4 w-4" />
              Open folder
            </button>
          </>
        }
      />

      <Row
        title="Storage limit"
        description="When recordings pass this, the oldest clips go first. Favorites are kept."
        control={
          <NumberField
            label="Storage limit"
            unit="GB"
            min={1}
            max={100_000}
            value={settings().maxStorageGb}
            onCommit={(maxStorageGb) => update({ maxStorageGb })}
          />
        }
      >
        <div class="mt-3 flex items-center gap-3" data-testid="recording-usage">
          <div class="h-1.5 flex-1 overflow-hidden rounded-full bg-black/30">
            <div
              class="h-full rounded-full bg-lol-gold"
              style={{ width: `${(usedShare() * 100).toFixed(1)}%` }}
            />
          </div>
          <span class="font-num shrink-0 text-[13px] text-lol-text-bright">
            {formatStorage(storage()?.usedBytes ?? 0)} of {settings().maxStorageGb} GB
          </span>
        </div>
      </Row>

      <Row
        title="Delete full games after"
        description="Full recordings take the most room. Clips cut from them stay."
        control={
          <NumberField
            label="Delete full games after"
            unit="days"
            min={1}
            max={3650}
            value={settings().keepFullGamesDays}
            onCommit={(keepFullGamesDays) => update({ keepFullGamesDays })}
          />
        }
      />
    </Section>
  );
}
