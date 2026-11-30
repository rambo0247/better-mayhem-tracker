import {
  createEffect,
  createMemo,
  createSignal,
  For,
  onCleanup,
  onSettled,
  Show,
  untrack,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import type { ClipInfo, GameEvent } from "../bindings";
import { mediaUrl } from "../lib/asset-url";
import { buildMarkers, formatGameTime, type MarkerKind, type MarkerSide } from "../lib/gameEvents";
import {
  PLAYBACK_SPEEDS,
  SHOW_ALL_MARKERS,
  adjacentSeekMs,
  clipSpans,
  filterMarkers,
  isFiltered,
  placeMarkers,
  type MarkerFilter,
  type Playable,
} from "../lib/recordings";
import { FunnelIcon, ShieldIcon, SkullIcon, SwordsIcon } from "./icons";
import ClipEditor from "./ClipEditor";
import MarkerPills from "./MarkerPills";
import { type ClipRange, initialRange } from "../lib/clipEditor";
import { readPlayerVolume, writePlayerVolume } from "../lib/playerVolume";
import {
  BookmarkIcon,
  ExitFullscreenIcon,
  FullscreenIcon,
  PauseIcon,
  PlayIcon,
  SkipBackIcon,
  SkipForwardIcon,
  VolumeIcon,
  VolumeOffIcon,
} from "./recordingIcons";

// The viewer's player, set after Outplayed's: the video, a wide scrubber with a
// marker above the track for each event, and a control bar under it.

const KIND_ROWS: { kind: MarkerKind; label: string; icon: () => JSX.Element }[] = [
  { kind: "kill", label: "Kills", icon: () => <SwordsIcon class="h-3.5 w-3.5" /> },
  { kind: "death", label: "My deaths", icon: () => <SkullIcon class="h-3.5 w-3.5" /> },
  { kind: "bookmark", label: "Bookmarks", icon: () => <BookmarkIcon class="h-3.5 w-3.5" /> },
  { kind: "ace", label: "Aces", icon: () => <ShieldIcon class="h-3.5 w-3.5" /> },
];

const SIDE_ROWS: { side: MarkerSide; label: string; color: string }[] = [
  { side: "me", label: "You", color: "bg-lol-gold" },
  { side: "ally", label: "Allies", color: "bg-lol-blue" },
  { side: "enemy", label: "Enemies", color: "bg-lol-loss" },
];

const clamp = (value: number, min: number, max: number) => Math.min(Math.max(value, min), max);

function toggled<T>(set: ReadonlySet<T>, value: T): Set<T> {
  const next = new Set(set);
  if (!next.delete(value)) next.add(value);
  return next;
}

// A button that opens a menu above itself, for the control bar
function PopMenu(props: {
  label: JSX.Element;
  title: string;
  active?: boolean;
  width?: string;
  children: (close: () => void) => JSX.Element;
}) {
  const [open, setOpen] = createSignal(false);
  let root: HTMLDivElement | undefined;

  createEffect(open, (isOpen) => {
    if (!isOpen) return;
    const onPointer = (e: PointerEvent) => {
      if (!root?.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      setOpen(false);
    };
    document.addEventListener("pointerdown", onPointer);
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("pointerdown", onPointer);
      document.removeEventListener("keydown", onKey, true);
    };
  });

  return (
    <div ref={(el) => (root = el)} class="relative">
      <button
        onClick={() => setOpen((o) => !o)}
        title={props.title}
        aria-label={props.title}
        aria-expanded={open() ? "true" : "false"}
        class={["btn btn-ghost btn-sm px-2", { "btn-active": props.active || open() }]}
      >
        {props.label}
      </button>
      <Show when={open()}>
        <div
          class={["menu absolute bottom-full right-0 z-30 mb-2 p-2", props.width ?? "w-44"]}
          role="menu"
        >
          {props.children(() => setOpen(false))}
        </div>
      </Show>
    </div>
  );
}

function ControlButton(props: {
  title: string;
  onClick: () => void;
  disabled?: boolean;
  children: JSX.Element;
}) {
  return (
    <button
      onClick={() => props.onClick()}
      title={props.title}
      aria-label={props.title}
      disabled={props.disabled}
      class="btn btn-ghost btn-sm w-8 px-0"
    >
      {props.children}
    </button>
  );
}

function MenuToggle(props: { pressed: boolean; onClick: () => void; children: JSX.Element }) {
  return (
    <button
      role="menuitemcheckbox"
      aria-checked={props.pressed ? "true" : "false"}
      onClick={() => props.onClick()}
      class={[
        "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[13px] transition-colors hover:bg-white/[0.06]",
        props.pressed ? "text-lol-text-bright" : "text-lol-text/60",
      ]}
    >
      <span
        class={[
          "flex h-3.5 w-3.5 shrink-0 items-center justify-center rounded-[3px] border",
          props.pressed ? "border-lol-gold bg-lol-gold text-lol-dark" : "border-lol-border",
        ]}
      >
        <Show when={props.pressed}>
          <svg
            viewBox="0 0 12 12"
            class="h-2.5 w-2.5"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
          >
            <path d="m2.5 6.5 2.2 2.2 4.8-5" stroke-linecap="round" stroke-linejoin="round" />
          </svg>
        </Show>
      </span>
      {props.children}
    </button>
  );
}

export default function RecordingPlayer(props: {
  /** The video that plays */
  source: Playable;
  events: GameEvent[];
  /** Every clip of the game; the recording's show as spans on the track */
  clips: ClipInfo[];
  /** Where to start once the video loads, in its own time */
  startMs: number;
  /** Asks the player to seek, in the video's own time; a new object each time */
  seek: { ms: number } | null;
  /** The Clip and Highlight buttons, given the playhead in the video's own time */
  tools?: (now: () => number) => JSX.Element;
  /** The clip editor is open under the track */
  editing?: boolean;
  /** Saves the editor's selection as a clip, with its title */
  onCreateClip?: (range: ClipRange, title: string) => void;
  /** The title a clip of a range gets when none is typed */
  clipTitle?: (range: ClipRange) => string;
  onCancelEdit?: () => void;
  /** A clip is being saved */
  editBusy?: boolean;
}) {
  let video: HTMLVideoElement | undefined;
  let stage: HTMLDivElement | undefined;
  let track: HTMLDivElement | undefined;

  const [time, setTime] = createSignal(0);
  const [measured, setMeasured] = createSignal(0);
  const [playing, setPlaying] = createSignal(false);
  // Opens at the level last set in any player
  const saved = readPlayerVolume();
  const [volume, setVolume] = createSignal(saved.volume);
  const [muted, setMuted] = createSignal(saved.muted);
  const [speed, setSpeed] = createSignal(1);
  const [filter, setFilter] = createSignal<MarkerFilter>(SHOW_ALL_MARKERS);
  const [fullscreen, setFullscreen] = createSignal(false);
  const [broken, setBroken] = createSignal(false);
  const [hover, setHover] = createSignal<number | null>(null);
  // Fullscreen controls show while paused, and for a moment after the mouse moves
  const [awake, setAwake] = createSignal(true);
  let sleepTimer: ReturnType<typeof setTimeout> | undefined;
  const wake = () => {
    setAwake(true);
    clearTimeout(sleepTimer);
    sleepTimer = setTimeout(() => setAwake(false), 2500);
  };
  const controlsShown = () => awake() || !playing();
  onCleanup(() => clearTimeout(sleepTimer));
  // The clip editor's selection, set from the playhead as it opens
  const [editRange, setEditRange] = createSignal<ClipRange | null>(null);
  createEffect(
    () => props.editing === true,
    (open) => {
      if (!open) {
        setEditRange(null);
        return;
      }
      video?.pause();
      setEditRange(initialRange(untrack(time), untrack(duration)));
    },
  );
  let dragging = false;

  const src = createMemo(() => mediaUrl(props.source.kind, props.source.id));
  // The file's own length once it is known, else what the library recorded
  const duration = () => measured() || props.source.durationMs;

  const markers = createMemo(() => buildMarkers(props.events));
  const placed = createMemo(() =>
    filterMarkers(placeMarkers(markers(), { ...props.source, durationMs: duration() }), filter()),
  );
  // The marker row's width, so markers that would overlap share a pill
  const spans = createMemo(() =>
    props.source.kind === "recording" ? clipSpans(props.clips, props.source.id, duration()) : [],
  );

  const at = (ms: number) => `${clamp(duration() > 0 ? (ms / duration()) * 100 : 0, 0, 100)}%`;

  const seekTo = (ms: number) => {
    if (!video) return;
    const next = clamp(ms, 0, duration() || ms);
    video.currentTime = next / 1000;
    setTime(next);
  };
  const play = () => {
    // Editing, play previews the selection from its start
    const range = editRange();
    if (range && (time() < range.startMs || time() >= range.endMs - 50)) seekTo(range.startMs);
    void video?.play?.()?.catch(() => {});
  };
  const toggle = () => {
    if (!video) return;
    if (video.paused) play();
    else video.pause();
  };
  /** A new playhead time; a preview stops at the selection's end. */
  const playedTo = (ms: number) => {
    const range = editRange();
    if (range && video && !video.paused && ms >= range.endMs) {
      video.pause();
      video.currentTime = range.endMs / 1000;
      setTime(range.endMs);
      return;
    }
    setTime(ms);
  };
  const step = (direction: 1 | -1) => {
    const to = adjacentSeekMs(placed(), time(), direction);
    if (to !== null) seekTo(to);
  };

  // A new video starts where the page says, and plays
  const onLoadedMetadata = () => {
    if (!video) return;
    setBroken(false);
    if (Number.isFinite(video.duration)) setMeasured(Math.round(video.duration * 1000));
    video.playbackRate = speed();
    seekTo(props.startMs);
    play();
  };

  createEffect(
    () => props.seek,
    (request) => {
      if (!request) return;
      untrack(() => {
        seekTo(request.ms);
        play();
      });
    },
  );

  // The scrubber moves smoothly while playing, where timeupdate ticks a few times a second
  createEffect(playing, (isPlaying) => {
    if (!isPlaying) return;
    let frame = requestAnimationFrame(function tick() {
      if (video) playedTo(video.currentTime * 1000);
      frame = requestAnimationFrame(tick);
    });
    return () => cancelAnimationFrame(frame);
  });

  const setLevel = (next: number) => {
    if (!video) return;
    video.volume = clamp(next, 0, 1);
    video.muted = next === 0;
  };
  const toggleMute = () => {
    if (video) video.muted = !video.muted;
  };
  const chooseSpeed = (next: number) => {
    if (video) video.playbackRate = next;
  };
  const toggleFullscreen = () => {
    if (document.fullscreenElement) void document.exitFullscreen();
    else void stage?.requestFullscreen?.()?.catch(() => {});
  };

  onSettled(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const target = e.target instanceof Element ? e.target : null;
      if (target?.closest("input, textarea, select, [contenteditable]")) return;
      switch (e.key) {
        case "ArrowLeft":
          e.preventDefault();
          step(-1);
          break;
        case "ArrowRight":
          e.preventDefault();
          step(1);
          break;
        case " ":
        case "k":
          // A focused button takes the space itself
          if (target?.closest("button, a")) return;
          e.preventDefault();
          toggle();
          break;
        case "f":
          toggleFullscreen();
          break;
        case "m":
          toggleMute();
          break;
      }
    };
    const onFullscreen = () => setFullscreen(document.fullscreenElement === stage);
    window.addEventListener("keydown", onKey);
    document.addEventListener("fullscreenchange", onFullscreen);
    return () => {
      window.removeEventListener("keydown", onKey);
      document.removeEventListener("fullscreenchange", onFullscreen);
    };
  });

  const levelAt = (e: PointerEvent) => {
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    return clamp((e.clientX - rect.left) / rect.width, 0, 1);
  };

  const msAt = (e: PointerEvent) => {
    const rect = track!.getBoundingClientRect();
    return clamp((e.clientX - rect.left) / rect.width, 0, 1) * duration();
  };

  return (
    <div
      ref={(el) => (stage = el)}
      // Fullscreen, the video fills the screen and the controls float over its
      // bottom, fading out while it plays and the mouse rests
      class={[
        "flex flex-col bg-black",
        fullscreen() ? "relative h-full" : "rounded-lg",
        fullscreen() && !controlsShown() && "cursor-none",
      ]}
      onPointerMove={wake}
      data-testid="recording-player"
    >
      <div
        class={["min-h-0 bg-black", fullscreen() ? "absolute inset-0" : "relative aspect-video"]}
      >
        <video
          ref={(el) => {
            video = el;
            el.volume = saved.volume;
            el.muted = saved.muted;
          }}
          src={src()}
          preload="auto"
          playsinline
          class="absolute inset-0 h-full w-full object-contain"
          onClick={toggle}
          onLoadedMetadata={onLoadedMetadata}
          onDurationChange={() => {
            if (video && Number.isFinite(video.duration))
              setMeasured(Math.round(video.duration * 1000));
          }}
          onLoadStart={() => {
            setMeasured(0);
            setBroken(false);
          }}
          onTimeUpdate={() => video && !dragging && playedTo(video.currentTime * 1000)}
          onPlay={() => setPlaying(true)}
          onPause={() => setPlaying(false)}
          onEnded={() => setPlaying(false)}
          onVolumeChange={() => {
            if (!video) return;
            setVolume(video.volume);
            setMuted(video.muted);
            writePlayerVolume({ volume: video.volume, muted: video.muted });
          }}
          onRateChange={() => video && setSpeed(video.playbackRate)}
          onError={() => setBroken(true)}
        />
        <Show when={broken()}>
          <div class="absolute inset-0 flex items-center justify-center bg-black/80 px-6 text-center text-[14px] text-lol-text">
            This video can't be played. Its file may have been moved or deleted.
          </div>
        </Show>
        <Show when={!playing() && !broken()}>
          <button
            onClick={toggle}
            aria-label="Play"
            class="absolute left-1/2 top-1/2 flex h-14 w-14 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full bg-black/55 text-white ring-1 ring-white/20 transition-colors hover:bg-black/75"
          >
            <PlayIcon class="ml-0.5 h-6 w-6" fill="currentColor" />
          </button>
        </Show>
      </div>

      <div
        class={[
          "select-none px-4 pb-2.5 pt-1.5 transition-opacity duration-300",
          fullscreen()
            ? "absolute inset-x-0 bottom-0 bg-gradient-to-t from-black/90 via-black/60 to-transparent pt-10"
            : "border-t border-lol-line bg-[#0b1230]",
          fullscreen() && !controlsShown() && "pointer-events-none opacity-0",
        ]}
        data-testid="player-controls"
      >
        {/* The whole video's moments above its track */}
        <MarkerPills
          placed={placed()}
          startMs={0}
          endMs={duration()}
          events={props.events}
          onSeek={seekTo}
        />

        <div
          ref={(el) => (track = el)}
          role="slider"
          aria-label="Seek"
          aria-valuemin="0"
          aria-valuemax={Math.round(duration() / 1000)}
          aria-valuenow={Math.round(time() / 1000)}
          class="group relative h-4 cursor-pointer touch-none"
          onPointerDown={(e) => {
            dragging = true;
            track?.setPointerCapture(e.pointerId);
            seekTo(msAt(e));
          }}
          onPointerMove={(e) => {
            setHover(msAt(e));
            if (dragging) seekTo(msAt(e));
          }}
          onPointerUp={(e) => {
            dragging = false;
            track?.releasePointerCapture(e.pointerId);
          }}
          onPointerLeave={() => setHover(null)}
        >
          <div class="absolute inset-x-0 top-1/2 h-1.5 -translate-y-1/2 overflow-hidden rounded-full bg-white/15 transition-[height] group-hover:h-2">
            <For each={spans()}>
              {(span) => (
                <span
                  class="absolute inset-y-0 bg-lol-gold/40"
                  style={{ left: `${span.left * 100}%`, width: `${span.width * 100}%` }}
                  data-clip-span={span.id}
                />
              )}
            </For>
            <div class="absolute inset-y-0 left-0 bg-lol-gold" style={{ width: at(time()) }} />
            <Show when={editRange()}>
              {(range) => (
                <span
                  class="absolute inset-y-0 bg-lol-blue/80"
                  data-testid="clip-marking"
                  style={{
                    left: at(range().startMs),
                    width: `calc(${at(range().endMs)} - ${at(range().startMs)})`,
                  }}
                />
              )}
            </Show>
          </div>
          <span
            class="absolute top-1/2 h-3.5 w-3.5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-lol-gold-light opacity-0 shadow transition-opacity group-hover:opacity-100"
            style={{ left: at(time()) }}
          />
          <Show when={hover() !== null}>
            <span
              class="font-num pointer-events-none absolute -top-6 -translate-x-1/2 rounded-[3px] bg-black/85 px-1.5 text-[12px] leading-5 text-lol-text-bright"
              style={{ left: at(hover()!) }}
            >
              {formatGameTime(hover()!)}
            </span>
          </Show>
        </div>

        <Show when={editRange()}>
          {(range) => (
            <ClipEditor
              placed={placed()}
              events={props.events}
              src={src()}
              durationMs={duration()}
              nowMs={time()}
              range={range()}
              onRange={setEditRange}
              onPreview={(ms) => {
                video?.pause();
                seekTo(ms);
              }}
              onCancel={() => props.onCancelEdit?.()}
              onCreate={(title) => props.onCreateClip?.(range(), title)}
              suggestedTitle={props.clipTitle?.(range()) ?? "Untitled clip"}
              busy={props.editBusy ?? false}
            />
          )}
        </Show>

        <div class="mt-1.5 flex items-center gap-1">
          <ControlButton title={playing() ? "Pause" : "Play"} onClick={toggle}>
            <Show when={playing()} fallback={<PlayIcon class="h-4 w-4" fill="currentColor" />}>
              <PauseIcon class="h-4 w-4" fill="currentColor" />
            </Show>
          </ControlButton>
          <div class="group/volume flex items-center">
            <ControlButton title={muted() ? "Unmute" : "Mute"} onClick={toggleMute}>
              <Show when={muted() || volume() === 0} fallback={<VolumeIcon class="h-4 w-4" />}>
                <VolumeOffIcon class="h-4 w-4" />
              </Show>
            </ControlButton>
            <div
              role="slider"
              aria-label="Volume"
              aria-valuemin="0"
              aria-valuemax="100"
              aria-valuenow={Math.round((muted() ? 0 : volume()) * 100)}
              class="group/slider relative h-4 w-20 cursor-pointer touch-none"
              onPointerDown={(e) => {
                e.currentTarget.setPointerCapture(e.pointerId);
                setLevel(levelAt(e));
              }}
              onPointerMove={(e) => {
                if (e.currentTarget.hasPointerCapture(e.pointerId)) setLevel(levelAt(e));
              }}
            >
              <div class="absolute inset-x-0 top-1/2 h-1 -translate-y-1/2 overflow-hidden rounded-full bg-white/20">
                <div
                  class="h-full bg-lol-gold"
                  style={{ width: `${(muted() ? 0 : volume()) * 100}%` }}
                />
              </div>
              <span
                class="absolute top-1/2 h-3 w-3 -translate-x-1/2 -translate-y-1/2 rounded-full bg-lol-gold-light shadow"
                style={{ left: `${(muted() ? 0 : volume()) * 100}%` }}
              />
            </div>
          </div>
          <span
            class="font-num ml-2 shrink-0 whitespace-nowrap text-[13px] text-lol-text-bright"
            data-testid="clock"
          >
            {formatGameTime(time())}
            <span class="text-lol-text"> / {formatGameTime(duration())}</span>
          </span>
          <div class="ml-2 flex items-center">
            <ControlButton
              title="Previous event (Left arrow)"
              onClick={() => step(-1)}
              disabled={adjacentSeekMs(placed(), time(), -1) === null}
            >
              <SkipBackIcon class="h-4 w-4" />
            </ControlButton>
            <ControlButton
              title="Next event (Right arrow)"
              onClick={() => step(1)}
              disabled={adjacentSeekMs(placed(), time(), 1) === null}
            >
              <SkipForwardIcon class="h-4 w-4" />
            </ControlButton>
          </div>

          <div class="ml-auto flex items-center gap-1" data-slot="tools">
            {props.tools?.(time)}
          </div>

          <PopMenu
            title="Playback speed"
            label={<span class="font-num text-[13px] normal-case">{speed()}x</span>}
            width="w-28"
          >
            {(close) => (
              <For each={PLAYBACK_SPEEDS}>
                {(option) => (
                  <button
                    role="menuitemradio"
                    aria-checked={speed() === option ? "true" : "false"}
                    onClick={() => {
                      chooseSpeed(option);
                      close();
                    }}
                    class={[
                      "font-num flex w-full items-center justify-between rounded-md px-2 py-1 text-[13px] transition-colors hover:bg-white/[0.06]",
                      speed() === option ? "text-lol-gold" : "text-lol-text-bright",
                    ]}
                  >
                    {option}x
                    <Show when={speed() === option}>
                      <span class="h-1.5 w-1.5 rounded-full bg-lol-gold" />
                    </Show>
                  </button>
                )}
              </For>
            )}
          </PopMenu>

          <PopMenu
            title="Filter markers"
            active={isFiltered(filter())}
            width="w-48"
            label={<FunnelIcon class="h-3.5 w-3.5" />}
          >
            {() => (
              <div class="space-y-2">
                <div>
                  <div class="label px-2 pb-1 text-[11px]">Events</div>
                  <For each={KIND_ROWS}>
                    {(row) => (
                      <MenuToggle
                        pressed={filter().kinds.has(row.kind)}
                        onClick={() =>
                          setFilter((f) => ({ ...f, kinds: toggled(f.kinds, row.kind) }))
                        }
                      >
                        {row.icon()}
                        {row.label}
                      </MenuToggle>
                    )}
                  </For>
                </div>
                <div>
                  <div class="label px-2 pb-1 text-[11px]">Players</div>
                  <For each={SIDE_ROWS}>
                    {(row) => (
                      <MenuToggle
                        pressed={filter().sides.has(row.side)}
                        onClick={() =>
                          setFilter((f) => ({ ...f, sides: toggled(f.sides, row.side) }))
                        }
                      >
                        <span class={["h-2 w-2 rounded-full", row.color]} />
                        {row.label}
                      </MenuToggle>
                    )}
                  </For>
                </div>
                {/* Always there, so the menu keeps its height as filters change */}
                <button
                  onClick={() => setFilter(SHOW_ALL_MARKERS)}
                  disabled={!isFiltered(filter())}
                  class="label w-full px-2 text-left text-[11px] enabled:hover:text-lol-gold disabled:opacity-40"
                >
                  Show all
                </button>
              </div>
            )}
          </PopMenu>

          <Show when={document.fullscreenEnabled !== false}>
            <ControlButton
              title={fullscreen() ? "Exit fullscreen" : "Fullscreen"}
              onClick={toggleFullscreen}
            >
              <Show when={fullscreen()} fallback={<FullscreenIcon class="h-4 w-4" />}>
                <ExitFullscreenIcon class="h-4 w-4" />
              </Show>
            </ControlButton>
          </Show>
        </div>
      </div>
    </div>
  );
}
