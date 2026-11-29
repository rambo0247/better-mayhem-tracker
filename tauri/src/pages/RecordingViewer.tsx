import { createEffect, createMemo, createSignal, For, Show, untrack } from "solid-js";
import { useParams, useSearchParams } from "@solidjs/router";
import type { GameEvent, RecordedGame } from "../bindings";
import { api } from "../lib/api-shim";
import { useChampionData, getChampionName } from "../hooks/useChampions";
import { formatDateTime, formatDuration } from "../lib/format";
import { formatGameTime } from "../lib/gameEvents";
import {
  SEEK_LEAD_MS,
  clipKindLabel,
  parseViewerQuery,
  pickSource,
  startMsIn,
  videoMsAt,
  type PlaybackRequest,
  clipSpan,
} from "../lib/recordings";
import ChampionIcon from "../components/ChampionIcon";
import ClipThumb, { ClipOverlay } from "../components/ClipThumb";
import Kda from "../components/Kda";
import { queueLabel } from "../components/QueueSelect";
import RecordingPlayer from "../components/RecordingPlayer";
import { ChevronLeftIcon } from "../components/icons";
import { FilmIcon, ScissorsIcon } from "../components/recordingIcons";

const sourceKey = (source: { kind: string; id: number } | null) =>
  source ? `${source.kind}:${source.id}` : "";

function NothingToWatch() {
  return (
    <div class="panel flex flex-col items-center gap-3 px-8 py-14 text-center">
      <FilmIcon class="h-8 w-8 text-lol-gold/60" />
      <div class="max-w-md text-[14px] text-lol-text">
        This game has no recording or clips. They may have been deleted.
      </div>
      <a href="#/recordings" class="btn btn-primary mt-1">
        Back to recordings
      </a>
    </div>
  );
}

export default function RecordingViewer() {
  const params = useParams<{ gameId: string }>();
  const [search] = useSearchParams<{ clip?: string; t?: string; g?: string }>();
  const champData = useChampionData();

  const gameId = () => Number(params.gameId);
  const [game, setGame] = createSignal<RecordedGame | null>(null);
  const [loaded, setLoaded] = createSignal(false);
  const [events, setEvents] = createSignal<GameEvent[]>([]);
  // What the link asked for. A game time waits for the game, whose recording knows the offset.
  const opening = untrack(() => parseViewerQuery({ clip: search.clip, t: search.t, g: search.g }));
  const [request, setRequest] = createSignal<PlaybackRequest | null>(null);
  const [seek, setSeek] = createSignal<{ ms: number } | null>(null);

  const load = (id: number) =>
    api
      .getGameMedia(id)
      .then((found) => {
        setGame(() => found ?? null);
        setRequest((current) => {
          if (current || !found) return current;
          const videoMs =
            opening.videoMs ??
            (opening.gameMs !== undefined
              ? videoMsAt(found, opening.gameMs, SEEK_LEAD_MS)
              : undefined);
          return { clipId: opening.clipId, videoMs };
        });
      })
      .catch(() => setGame(null))
      .finally(() => setLoaded(true));

  createEffect(gameId, (id) => {
    if (!Number.isFinite(id)) {
      setLoaded(true);
      return;
    }
    let active = true;
    void load(id);
    void api
      .getGameEvents(id)
      .then((list) => active && setEvents(list ?? []))
      .catch(() => active && setEvents([]));
    const stop = api.onRecordingReady((readyId) => readyId === id && void load(id));
    return () => {
      active = false;
      stop();
    };
  });

  const source = createMemo(() => {
    const g = game();
    return g && request() ? pickSource(g, request()!) : null;
  });
  const startMs = createMemo(() => {
    const g = game();
    const s = source();
    return g && s ? startMsIn(g, s, request()!) : 0;
  });
  const hasFullGame = () => game()?.recording != null;
  // The clip the list marks: the one picked, none while the whole game plays from its start
  const selectedClipId = () => request()?.clipId;

  const select = (clipId: number | undefined) => {
    const g = game();
    if (!g) return;
    const next = { clipId };
    const nextSource = pickSource(g, next);
    // Staying in the same video, the player only has to move
    const sameVideo = sourceKey(nextSource) === sourceKey(source());
    setRequest(next);
    if (sameVideo && nextSource) setSeek({ ms: startMsIn(g, nextSource, next) });
  };

  // Clip: the first press marks where the clip starts, the second cuts it
  // from there to the playhead. Highlight joins every clip into one reel.
  const [marking, setMarking] = createSignal<number | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [toolNote, setToolNote] = createSignal<string | null>(null);

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setToolNote(null);
    try {
      await work();
    } catch (err) {
      setToolNote(err instanceof Error ? err.message.replace(/^.*Error: /, "") : String(err));
    } finally {
      setBusy(false);
    }
  };

  const clipButton = (now: () => number) => {
    const marked = marking();
    if (marked === null) {
      setMarking(now());
      setToolNote("Seek to the end, then Save clip");
      return;
    }
    const span = clipSpan(marked, now());
    if (!span) {
      setToolNote("A clip needs at least a second");
      return;
    }
    const id = gameId();
    void run(async () => {
      await api.createClip(id, span.startMs, span.endMs);
      setMarking(null);
      setToolNote("Clip saved");
    });
  };

  const highlight = () => {
    const id = gameId();
    void run(async () => {
      const reel = await api.createHighlight(id);
      await load(id);
      // The reel is its own video, so asking for it loads it from its start
      setRequest({ clipId: reel });
    });
  };

  const tools = (now: () => number) => (
    <>
      <Show when={toolNote()}>
        <span class="mr-2 max-w-[18rem] truncate text-[12px] text-lol-text" role="status">
          {toolNote()}
        </span>
      </Show>
      <Show when={source()?.kind === "recording"}>
        <Show when={marking() !== null}>
          <button
            class="btn btn-sm"
            disabled={busy()}
            onClick={() => {
              setMarking(null);
              setToolNote(null);
            }}
          >
            Cancel
          </button>
        </Show>
        <button
          class={["btn btn-sm", marking() !== null && "btn-active"]}
          disabled={busy()}
          title="Cut a clip from the full game"
          onClick={() => clipButton(now)}
        >
          <ScissorsIcon class="h-4 w-4" />
          {marking() === null
            ? "Clip"
            : `Save clip · ${formatGameTime(Math.abs(now() - marking()!))}`}
        </button>
      </Show>
      <Show when={(game()?.clips.filter((c) => c.source !== "reel").length ?? 0) > 0}>
        <button
          class="btn btn-sm"
          disabled={busy()}
          title="Join every clip of this game into one highlight reel"
          onClick={highlight}
        >
          <FilmIcon class="h-4 w-4" />
          Highlight
        </button>
      </Show>
    </>
  );

  const champName = () => {
    const id = game()?.championId;
    return id == null ? "" : getChampionName(champData(), id);
  };

  const header = (g: RecordedGame) => (
    <div class="flex flex-wrap items-center gap-x-4 gap-y-2">
      <a href="#/recordings" class="btn btn-sm" title="Back to recordings">
        <ChevronLeftIcon class="h-3.5 w-3.5" />
        Recordings
      </a>
      <Show when={g.championId}>{(id) => <ChampionIcon championId={id()} size={40} />}</Show>
      <div class="min-w-0">
        <div class="flex flex-wrap items-center gap-x-2.5">
          <Show when={g.win != null}>
            <span
              class={[
                "slant-sm inline-block px-2 font-display text-[13px] font-extrabold italic leading-5 tracking-[0.08em]",
                g.win ? "bg-lol-win/15 text-lol-win" : "bg-lol-loss/15 text-lol-loss",
              ]}
            >
              {g.win ? "VICTORY" : "DEFEAT"}
            </span>
          </Show>
          <h1 class="truncate font-display text-[20px] font-bold text-lol-text-bright">
            {champName() || `Game ${g.gameId}`}
          </h1>
          <Show when={g.kills != null}>
            <span class="font-num text-[16px] font-semibold text-lol-text-bright">
              <Kda kills={g.kills!} deaths={g.deaths ?? 0} assists={g.assists ?? 0} />
            </span>
          </Show>
        </div>
        <div class="mt-0.5 text-[12px] text-lol-text">
          <Show when={g.gameCreation != null} fallback="Date unknown">
            {formatDateTime(g.gameCreation!)}
          </Show>
          <Show when={g.queueId != null}>
            {" · "}
            {queueLabel(g.queueId!)}
          </Show>
          <Show when={g.gameDuration != null}>
            {" · "}
            <span class="font-num text-[13px]">{formatDuration(g.gameDuration!)}</span>
          </Show>
        </div>
      </div>
    </div>
  );

  return (
    <div class="max-w-[1320px] space-y-4 pt-4">
      <Show
        when={loaded()}
        fallback={<div class="label mt-20 text-center text-[12px]">Loading…</div>}
      >
        <Show when={game()} fallback={<NothingToWatch />}>
          {(g) => (
            <>
              {header(g())}
              <Show when={source()} fallback={<NothingToWatch />}>
                {(playable) => (
                  <div class="@container">
                    <div class="grid gap-4 @4xl:grid-cols-[minmax(0,1fr)_17rem]">
                      <div class="min-w-0 overflow-hidden rounded-lg border border-lol-border">
                        <RecordingPlayer
                          source={playable()}
                          events={events()}
                          clips={g().clips}
                          startMs={startMs()}
                          seek={seek()}
                          tools={tools}
                          marking={marking()}
                        />
                      </div>

                      <aside class="panel flex min-h-0 flex-col overflow-hidden @4xl:max-h-[calc(100vh-14rem)]">
                        <div class="panel-head min-h-11 py-2">
                          <span class="section-title">Clips</span>
                          <span class="font-num text-[13px] text-lol-text">{g().clips.length}</span>
                        </div>
                        <div
                          class="min-h-0 flex-1 space-y-1 overflow-y-auto p-2"
                          data-testid="clip-list"
                        >
                          <Show when={hasFullGame()}>
                            <button
                              onClick={() => select(undefined)}
                              aria-pressed={selectedClipId() === undefined ? "true" : "false"}
                              class={[
                                "group flex w-full items-center gap-3 rounded-md p-1.5 text-left transition-colors hover:bg-white/[0.05]",
                                selectedClipId() === undefined
                                  ? "bg-lol-gold/10 ring-1 ring-lol-gold/40"
                                  : "",
                              ]}
                            >
                              <span class="flex aspect-video w-24 shrink-0 items-center justify-center rounded-md bg-black/40 text-lol-text/50">
                                <FilmIcon class="h-5 w-5" />
                              </span>
                              <span class="min-w-0">
                                <span class="block truncate text-[14px] font-medium text-lol-text-bright">
                                  Full game
                                </span>
                                <span class="font-num text-[12px] text-lol-text">
                                  {formatGameTime(g().recording!.durationMs)}
                                </span>
                              </span>
                            </button>
                          </Show>
                          <For each={g().clips} keyed={(clip) => clip.id}>
                            {(clip) => (
                              <button
                                onClick={() => select(clip().id)}
                                aria-pressed={selectedClipId() === clip().id ? "true" : "false"}
                                data-clip-id={clip().id}
                                class={[
                                  "group flex w-full items-center gap-3 rounded-md p-1.5 text-left transition-colors hover:bg-white/[0.05]",
                                  selectedClipId() === clip().id
                                    ? "bg-lol-gold/10 ring-1 ring-lol-gold/40"
                                    : "",
                                ]}
                              >
                                <ClipThumb clip={clip()} class="w-24 shrink-0 rounded-md">
                                  <ClipOverlay clip={clip()} />
                                </ClipThumb>
                                <span class="min-w-0">
                                  <span class="label block truncate text-[11px] text-lol-gold">
                                    {clipKindLabel(clip().kind)}
                                  </span>
                                  <span class="block truncate text-[14px] font-medium text-lol-text-bright">
                                    {clip().title}
                                  </span>
                                </span>
                              </button>
                            )}
                          </For>
                          <Show when={g().clips.length === 0}>
                            <div class="px-2 py-4 text-[13px] text-lol-text">
                              No clips were cut from this game.
                            </div>
                          </Show>
                        </div>
                      </aside>
                    </div>
                  </div>
                )}
              </Show>
            </>
          )}
        </Show>
      </Show>
    </div>
  );
}
