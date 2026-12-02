import { createEffect, createMemo, createSignal, For, onSettled, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import type { ClipInfo, RecordedGame, RecordingStorage } from "../bindings";
import { api } from "../lib/api-shim";
import { useIpc } from "../hooks/useIpc";
import { useViewState } from "../hooks/useViewState";
import { useChampionData, getChampionName } from "../hooks/useChampions";
import { refreshMediaCounts } from "../hooks/useMediaCounts";
import {
  NO_FILTERS,
  activeFilters,
  championsIn,
  clipKindLabel,
  flattenClips,
  groupGames,
  kindsIn,
  storageShare,
  viewerPath,
  type FlatItem,
  type GameGroup,
  type RecordingFilters,
} from "../lib/recordings";
import { formatDateTime, formatDuration, kdaRatio } from "../lib/format";
import { formatGameTime } from "../lib/gameEvents";
import { reportFirstContent } from "../lib/perf";
import ChampionIcon from "../components/ChampionIcon";
import ClipThumb, { ClipOverlay, CoverThumb } from "../components/ClipThumb";
import FilterMenu, { FilterField } from "../components/FilterMenu";
import Kda from "../components/Kda";
import PageHeader from "../components/PageHeader";
import { queueLabel } from "../components/QueueSelect";
import Select from "../components/Select";
import { FolderOpenIcon } from "../components/SettingsIcons";
import { StarIcon } from "../components/icons";
import { FilmIcon, PencilIcon, PlayIcon, TrashIcon, VideoIcon } from "../components/recordingIcons";
import { RECORDING_SETTING, formatStorage, parseRecordingSettings } from "./settings-model";

type View = "games" | "grid";

const REVEAL_TITLE = api.platform === "darwin" ? "Show in Finder" : "Show in Explorer";

/** What the cards and headers can do to the library; the page owns the calls. */
interface Actions {
  favorite: (clip: ClipInfo) => void;
  favoriteGame: (game: RecordedGame) => void;
  rename: (clip: ClipInfo, title: string) => void;
  reveal: (kind: "clip" | "recording", id: number) => void;
  removeClip: (clip: ClipInfo) => void;
  /** Everything of the game, or (`fullGameOnly`) its full recording, keeping the clips */
  removeGame: (game: RecordedGame, fullGameOnly: boolean) => void;
}

// ---- Small pieces ----

function IconButton(props: {
  title: string;
  onClick: () => void;
  active?: boolean;
  danger?: boolean;
  children: JSX.Element;
}) {
  return (
    <button
      onClick={() => props.onClick()}
      title={props.title}
      aria-label={props.title}
      class={[
        "btn btn-ghost btn-sm w-7 px-0",
        props.active ? "text-amber-400" : "",
        props.danger ? "hover:text-lol-loss" : "",
      ]}
    >
      {props.children}
    </button>
  );
}

// The delete prompt, in the place of the buttons that opened it
function ConfirmDelete(props: { what: string; onConfirm: () => void; onCancel: () => void }) {
  return (
    <div class="flex items-center gap-1.5 pl-1.5" role="group" aria-label={`Delete ${props.what}?`}>
      <span class="label text-[11px] text-lol-loss">Delete {props.what}?</span>
      <button onClick={() => props.onConfirm()} class="btn btn-danger btn-sm">
        Delete
      </button>
      <button onClick={() => props.onCancel()} class="btn btn-sm">
        Keep
      </button>
    </div>
  );
}

// A game's delete prompt: everything by default, or only the full game when
// there are clips worth keeping
function ConfirmGameDelete(props: {
  game: RecordedGame;
  onConfirm: (fullGameOnly: boolean) => void;
  onCancel: () => void;
}) {
  const clips = () => props.game.clips.length;
  const both = () => props.game.recording != null && clips() > 0;
  return (
    <div class="flex items-center gap-1.5 pl-1.5" role="group" aria-label="Delete this game?">
      <span class="label text-[11px] text-lol-loss">
        {props.game.recording && clips() > 0
          ? `Delete the full game and ${clips()} clip${clips() === 1 ? "" : "s"}?`
          : props.game.recording
            ? "Delete the full game?"
            : `Delete ${clips()} clip${clips() === 1 ? "" : "s"}?`}
      </span>
      <button onClick={() => props.onConfirm(false)} class="btn btn-danger btn-sm">
        Delete
      </button>
      <Show when={both()}>
        <button
          onClick={() => props.onConfirm(true)}
          class="btn btn-sm"
          title="Delete the full game and keep its clips"
        >
          Full game only
        </button>
      </Show>
      <button onClick={() => props.onCancel()} class="btn btn-sm">
        Keep
      </button>
    </div>
  );
}

function StorageMeter(props: { storage: RecordingStorage | null; maxGb: number }) {
  const used = () => props.storage?.usedBytes ?? 0;
  const share = () => storageShare(used(), props.maxGb);
  return (
    <div
      class="flex h-9 items-center gap-2.5 rounded-lg border border-lol-border bg-[#0b1230] px-3"
      title={props.storage?.folder}
      data-testid="storage-meter"
    >
      <VideoIcon class="h-3.5 w-3.5 text-lol-gold" />
      <div class="w-24">
        <div class="h-1.5 overflow-hidden rounded-full bg-white/10">
          <div
            class={[
              "h-full rounded-full",
              share() > 0.9 ? "bg-lol-loss" : "bg-gradient-to-r from-lol-gold to-lol-gold-light",
            ]}
            style={{ width: `${share() * 100}%` }}
          />
        </div>
      </div>
      <span class="font-num text-[13px] text-lol-text-bright">
        {formatStorage(used())}
        <span class="text-lol-text"> of {props.maxGb} GB</span>
      </span>
    </div>
  );
}

// ---- A clip ----

function ClipCard(props: {
  game: RecordedGame;
  clip: ClipInfo;
  actions: Actions;
  // The flat grid names the game each clip came from
  showGame?: boolean;
  champName: string;
}) {
  const [renaming, setRenaming] = createSignal(false);
  const [confirming, setConfirming] = createSignal(false);
  const open = () => `#${viewerPath(props.game.gameId, { clipId: props.clip.id })}`;

  let settled = false;
  const finishRename = (input: HTMLInputElement, save: boolean) => {
    if (settled) return;
    settled = true;
    const title = input.value.trim();
    setRenaming(false);
    if (save && title && title !== props.clip.title) props.actions.rename(props.clip, title);
  };

  return (
    <div class="min-w-0" data-clip-card>
      <a
        href={open()}
        title={`Play ${props.clip.title}`}
        class="group block rounded-md ring-1 ring-white/10 transition-shadow hover:ring-lol-gold/60"
      >
        <ClipThumb clip={props.clip} class="rounded-md">
          <ClipOverlay clip={props.clip} />
          <Show when={props.showGame}>
            <GameBadge game={props.game} champName={props.champName} />
          </Show>
        </ClipThumb>
      </a>
      <div class="mt-1.5 min-w-0">
        <div class="label truncate text-[11px] text-lol-gold">{clipKindLabel(props.clip.kind)}</div>
        <Show
          when={renaming()}
          fallback={
            <div
              class="truncate text-[14px] font-medium text-lol-text-bright"
              title={props.clip.title}
            >
              {props.clip.title}
            </div>
          }
        >
          <input
            type="text"
            value={props.clip.title}
            aria-label="Clip name"
            class="input h-7 w-full px-2 py-0 text-[13px]"
            ref={(el) => {
              settled = false;
              queueMicrotask(() => {
                el.focus();
                el.select();
              });
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") finishRename(e.currentTarget, true);
              if (e.key === "Escape") finishRename(e.currentTarget, false);
            }}
            onBlur={(e) => finishRename(e.currentTarget, true)}
          />
        </Show>
        <Show when={props.showGame}>
          <GameLine game={props.game} />
        </Show>
      </div>
      <div class="-ml-1.5 mt-1 flex h-7 items-center gap-0.5">
        <Show
          when={!confirming()}
          fallback={
            <ConfirmDelete
              what="clip"
              onConfirm={() => props.actions.removeClip(props.clip)}
              onCancel={() => setConfirming(false)}
            />
          }
        >
          <IconButton
            title={props.clip.favorite ? "Remove from favorites" : "Add to favorites"}
            active={props.clip.favorite}
            onClick={() => props.actions.favorite(props.clip)}
          >
            <StarIcon class="h-3.5 w-3.5" fill={props.clip.favorite ? "currentColor" : "none"} />
          </IconButton>
          <IconButton title="Rename" onClick={() => setRenaming(true)}>
            <PencilIcon class="h-3.5 w-3.5" />
          </IconButton>
          <IconButton
            title={REVEAL_TITLE}
            onClick={() => props.actions.reveal("clip", props.clip.id)}
          >
            <FolderOpenIcon class="h-3.5 w-3.5" />
          </IconButton>
          <IconButton title="Delete" danger onClick={() => setConfirming(true)}>
            <TrashIcon class="h-3.5 w-3.5" />
          </IconButton>
        </Show>
      </div>
    </div>
  );
}

// Which game a card in the flat grid came from, over its picture: the
// champion played and whether it was won
function GameBadge(props: { game: RecordedGame; champName: string }) {
  return (
    <span
      class="absolute bottom-1 left-1 flex h-6 items-center gap-[3px] rounded-[4px] bg-black/75 px-[3px]"
      data-game-badge
    >
      <Show when={props.game.championId}>
        {(id) => <ChampionIcon championId={id()} size={18} title={props.champName} />}
      </Show>
      <Show when={props.game.win != null}>
        <span
          class={[
            // Its capitals sit a hair low in their line, so lifted to the middle
            "font-display relative -top-[0.5px] px-[3px] text-[11px] font-bold leading-none",
            props.game.win ? "text-lol-win" : "text-lol-loss",
          ]}
        >
          {props.game.win ? "WIN" : "LOSS"}
        </span>
      </Show>
    </span>
  );
}

// Under a card in the flat grid: when the game was. The badge on the picture
// already shows the champion.
function GameLine(props: { game: RecordedGame }) {
  return (
    <Show when={props.game.gameCreation}>
      {(created) => (
        <div class="mt-0.5 truncate text-[12px] text-lol-text">{formatDateTime(created())}</div>
      )}
    </Show>
  );
}

// A game's kept recording: first in its game's grid, and in the flat grid
function FullGameCard(props: {
  game: RecordedGame;
  actions: Actions;
  champName: string;
  showGame?: boolean;
}) {
  const recording = () => props.game.recording!;
  return (
    <div class="min-w-0">
      <a
        href={`#${viewerPath(props.game.gameId)}`}
        title="Watch the full game"
        class="group block rounded-md ring-1 ring-white/10 transition-shadow hover:ring-lol-gold/60"
      >
        <CoverThumb recording={recording()} class="rounded-md">
          <span class="absolute inset-0 flex items-center justify-center bg-black/40 text-white opacity-0 transition-opacity group-hover:opacity-100">
            <PlayIcon class="h-7 w-7" fill="currentColor" />
          </span>
          <span class="font-num absolute bottom-1 right-1 rounded-[3px] bg-black/75 px-1 text-[11px] font-semibold leading-4 text-lol-text-bright">
            {formatGameTime(recording().durationMs)}
          </span>
          <Show when={props.showGame}>
            <GameBadge game={props.game} champName={props.champName} />
          </Show>
        </CoverThumb>
      </a>
      <div class="mt-1.5 min-w-0">
        <div class="label truncate text-[11px] text-lol-gold">Recording</div>
        <div class="truncate text-[14px] font-medium text-lol-text-bright">Full game</div>
        <Show when={props.showGame}>
          <GameLine game={props.game} />
        </Show>
      </div>
      <div class="-ml-1.5 mt-1 flex h-7 items-center gap-0.5">
        <IconButton
          title={recording().favorite ? "Remove from favorites" : "Add to favorites"}
          active={recording().favorite}
          onClick={() => props.actions.favoriteGame(props.game)}
        >
          <StarIcon class="h-3.5 w-3.5" fill={recording().favorite ? "currentColor" : "none"} />
        </IconButton>
      </div>
    </div>
  );
}

// ---- A game ----

function GameSection(props: { group: GameGroup; actions: Actions; champName: string }) {
  const game = () => props.group.game;
  const [confirming, setConfirming] = createSignal(false);
  const result = () => (game().win == null ? null : game().win ? "VICTORY" : "DEFEAT");

  return (
    <section class="panel overflow-hidden" data-game-id={game().gameId}>
      <header class="relative flex flex-wrap items-center gap-x-4 gap-y-2 border-b border-lol-line bg-black/15 py-3 pl-5 pr-4">
        <span
          class={[
            "absolute inset-y-0 left-0 w-[3px]",
            game().win == null ? "bg-white/25" : game().win ? "bg-lol-win" : "bg-lol-loss",
          ]}
        />
        <Show
          when={game().championId}
          fallback={
            <span class="flex h-11 w-11 items-center justify-center rounded-md bg-lol-raised text-lol-text">
              <FilmIcon class="h-5 w-5" />
            </span>
          }
        >
          {(id) => <ChampionIcon championId={id()} size={44} />}
        </Show>
        <div class="min-w-0">
          <div class="flex flex-wrap items-center gap-x-2.5">
            <Show when={result()}>
              {(text) => (
                <span
                  class={[
                    "slant-sm inline-block px-2 font-display text-[13px] font-extrabold italic leading-5 tracking-[0.08em]",
                    game().win ? "bg-lol-win/15 text-lol-win" : "bg-lol-loss/15 text-lol-loss",
                  ]}
                >
                  {text()}
                </span>
              )}
            </Show>
            <span class="font-display text-[18px] font-bold text-lol-text-bright">
              {props.champName || `Game ${game().gameId}`}
            </span>
            <Show when={game().kills != null}>
              <span class="font-num text-[16px] font-semibold text-lol-text-bright">
                <Kda
                  kills={game().kills!}
                  deaths={game().deaths ?? 0}
                  assists={game().assists ?? 0}
                />
              </span>
              <span class="font-num text-[13px] text-lol-text">
                {kdaRatio(game().kills!, game().deaths ?? 0, game().assists ?? 0)} KDA
              </span>
            </Show>
          </div>
          <div class="mt-0.5 text-[12px] text-lol-text">
            <Show when={game().gameCreation != null} fallback="Date unknown">
              {formatDateTime(game().gameCreation!)}
            </Show>
            <Show when={game().queueId != null}>
              {" · "}
              {queueLabel(game().queueId!)}
            </Show>
            <Show when={game().gameDuration != null}>
              {" · "}
              <span class="font-num text-[13px]">{formatDuration(game().gameDuration!)}</span>
            </Show>
          </div>
        </div>

        <div class="ml-auto flex items-center gap-2">
          <Show
            when={!confirming()}
            fallback={
              <ConfirmGameDelete
                game={game()}
                onConfirm={(fullGameOnly) => {
                  setConfirming(false);
                  props.actions.removeGame(game(), fullGameOnly);
                }}
                onCancel={() => setConfirming(false)}
              />
            }
          >
            <Show when={game().recording}>
              {(recording) => (
                <IconButton
                  title={`${REVEAL_TITLE} (full game)`}
                  onClick={() => props.actions.reveal("recording", recording().id)}
                >
                  <FolderOpenIcon class="h-3.5 w-3.5" />
                </IconButton>
              )}
            </Show>
            <IconButton title="Delete this game" danger onClick={() => setConfirming(true)}>
              <TrashIcon class="h-3.5 w-3.5" />
            </IconButton>
          </Show>
        </div>
      </header>

      <Show when={props.group.clips.length > 0 || props.group.fullGame}>
        <div class="grid grid-cols-[repeat(auto-fill,minmax(12.5rem,1fr))] gap-x-4 gap-y-3 p-4">
          <Show when={props.group.fullGame}>
            <FullGameCard game={game()} actions={props.actions} champName={props.champName} />
          </Show>
          <For each={props.group.clips} keyed={(clip) => clip.id}>
            {(clip) => (
              <ClipCard
                game={game()}
                clip={clip()}
                actions={props.actions}
                champName={props.champName}
              />
            )}
          </For>
        </div>
      </Show>
    </section>
  );
}

// ---- Page ----

export default function Recordings() {
  const champData = useChampionData();
  const { data, refetch } = useIpc(() => api.getRecordedGames());
  const [storage, setStorage] = createSignal<RecordingStorage | null>(null);
  const [settings, setSettings] = createSignal(parseRecordingSettings(undefined));

  const [view, setView] = useViewState<View>("recordings.view", "games");
  const [championId, setChampionId] = useViewState<number | undefined>(
    "recordings.champion",
    undefined,
  );
  const [kind, setKind] = useViewState<string | undefined>("recordings.kind", undefined);
  const [favoritesOnly, setFavoritesOnly] = useViewState("recordings.favorites", false);
  const [fullGameOnly, setFullGameOnly] = useViewState("recordings.fullGame", false);

  const refreshStorage = () =>
    void api
      .getRecordingStorage()
      .then((s) => s && setStorage(s))
      .catch(() => {});

  onSettled(() => {
    refreshStorage();
    void api
      .getSetting(RECORDING_SETTING)
      .then((raw) => setSettings(parseRecordingSettings(raw)))
      .catch(() => {});
    // Clips land a moment after a game ends, and may come from a game played with this page open
    return api.onRecordingReady(() => {
      void refetch();
      refreshStorage();
    });
  });

  const games = createMemo(() => data() ?? []);
  const filters = createMemo<RecordingFilters>(() => ({
    championId: championId(),
    kind: kind(),
    favoritesOnly: favoritesOnly(),
    fullGameOnly: fullGameOnly(),
  }));
  const groups = createMemo(() => groupGames(games(), filters()));
  const flat = createMemo(() => flattenClips(groups()));
  const clipCount = createMemo(() => games().reduce((n, g) => n + g.clips.length, 0));
  const champName = (id: number | null) => (id == null ? "" : getChampionName(champData(), id));

  const afterChange = () => {
    void refetch();
    refreshStorage();
    void refreshMediaCounts();
  };
  const run = (change: Promise<void>, then = afterChange) =>
    void change.then(then).catch((err) => console.error("Recording change failed:", err));
  const actions: Actions = {
    favorite: (clip) => run(api.setClipFavorite(clip.id, !clip.favorite), () => void refetch()),
    favoriteGame: (game) => {
      const recording = game.recording;
      if (recording)
        run(api.setRecordingFavorite(recording.id, !recording.favorite), () => void refetch());
    },
    rename: (clip, title) => run(api.renameClip(clip.id, title), () => void refetch()),
    reveal: (mediaKind, id) => run(api.revealMedia(mediaKind, id), () => {}),
    removeClip: (clip) => run(api.deleteClip(clip.id)),
    removeGame: (game, fullGameOnly) =>
      run(
        (async () => {
          if (game.recording) await api.deleteRecording(game.gameId);
          if (!fullGameOnly) for (const clip of game.clips) await api.deleteClip(clip.id);
        })(),
      ),
  };

  const reset = () => {
    setChampionId(NO_FILTERS.championId);
    setKind(NO_FILTERS.kind);
    setFavoritesOnly(NO_FILTERS.favoritesOnly);
    setFullGameOnly(NO_FILTERS.fullGameOnly);
  };

  const subtitle = () => (
    <Show when={games().length > 0} fallback="Clips and full games, saved as you play">
      <span class="font-num text-[14px] font-semibold text-lol-text-bright">{clipCount()}</span>{" "}
      {clipCount() === 1 ? "clip" : "clips"} across{" "}
      <span class="font-num text-[14px] font-semibold text-lol-text-bright">{games().length}</span>{" "}
      {games().length === 1 ? "game" : "games"}
    </Show>
  );

  const headerActions = (
    <>
      <StorageMeter storage={storage()} maxGb={settings().maxStorageGb} />
      <div class="seg" role="group" aria-label="View">
        <button
          onClick={() => setView("games")}
          aria-pressed={view() === "games" ? "true" : "false"}
          class="seg-item"
        >
          By game
        </button>
        <button
          onClick={() => setView("grid")}
          aria-pressed={view() === "grid" ? "true" : "false"}
          class="seg-item"
        >
          Grid
        </button>
      </div>
      <FilterMenu active={activeFilters(filters())} onReset={reset}>
        <FilterField label="Champion">
          <Select
            value={championId()}
            options={[
              { value: undefined, label: "All Champions" },
              ...championsIn(games())
                .map((id) => ({
                  value: id as number | undefined,
                  label: champName(id) || `Champion ${id}`,
                }))
                .sort((a, b) => a.label.localeCompare(b.label)),
            ]}
            onChange={setChampionId}
            class="w-full"
            aria-label="Champion"
          />
        </FilterField>
        <FilterField label="Event">
          <Select
            value={kind()}
            options={[
              { value: undefined, label: "All Events" },
              ...kindsIn(games()).map((k) => ({
                value: k as string | undefined,
                label: clipKindLabel(k),
              })),
            ]}
            onChange={setKind}
            class="w-full"
            aria-label="Event"
          />
        </FilterField>
        <button
          onClick={() => setFavoritesOnly((v) => !v)}
          aria-pressed={favoritesOnly() ? "true" : "false"}
          class={["btn btn-sm w-full justify-start", { "btn-active": favoritesOnly() }]}
        >
          <StarIcon
            class={["h-3.5 w-3.5", { "text-amber-400": favoritesOnly() }]}
            fill={favoritesOnly() ? "currentColor" : "none"}
          />
          Favorites only
        </button>
        <button
          onClick={() => setFullGameOnly((v) => !v)}
          aria-pressed={fullGameOnly() ? "true" : "false"}
          class={["btn btn-sm w-full justify-start", { "btn-active": fullGameOnly() }]}
        >
          <FilmIcon class="h-3.5 w-3.5" />
          Full game kept
        </button>
      </FilterMenu>
    </>
  );

  createEffect(data, (d) => {
    if (d) reportFirstContent();
  });

  return (
    <div class="max-w-[1320px] space-y-6">
      <PageHeader
        kicker="Play"
        title="Recordings"
        subtitle={subtitle()}
        actions={headerActions}
        class="pb-0"
      />

      <Show
        when={data()}
        fallback={<div class="label mt-20 text-center text-[12px]">Loading…</div>}
      >
        <Show
          when={games().length > 0}
          fallback={
            <div class="panel flex flex-col items-center gap-3 px-8 py-14 text-center">
              <VideoIcon class="h-8 w-8 text-lol-gold/60" />
              <div class="max-w-lg text-[14px] text-lol-text">
                <Show
                  when={settings().enabled}
                  fallback="Nothing recorded yet. Turn on Record games in Settings, and your games are recorded as you play, with clips of your best moments saved when each game ends."
                >
                  Recording is on, so the next game you play will show up here, with clips of its
                  best moments.
                </Show>
              </div>
              <a href="#/settings?section=recording" class="btn btn-primary mt-1">
                Open recording settings
              </a>
            </div>
          }
        >
          <Show
            when={groups().length > 0}
            fallback={
              <div class="panel flex flex-col items-center gap-3 px-8 py-14 text-center">
                <FilmIcon class="h-8 w-8 text-lol-gold/60" />
                <div class="text-[14px] text-lol-text">
                  No recordings match the current filters.{" "}
                  <button onClick={reset} class="font-semibold text-lol-gold hover:underline">
                    Clear filters
                  </button>
                </div>
              </div>
            }
          >
            <Show
              when={view() === "games"}
              fallback={
                <div class="grid grid-cols-[repeat(auto-fill,minmax(14rem,1fr))] gap-x-4 gap-y-3">
                  <For
                    each={flat()}
                    keyed={(item: FlatItem) => item.clip?.id ?? `game-${item.game.gameId}`}
                  >
                    {(item) => (
                      <Show
                        when={item().clip}
                        fallback={
                          <FullGameCard
                            game={item().game}
                            actions={actions}
                            champName={champName(item().game.championId)}
                            showGame
                          />
                        }
                      >
                        {(clip) => (
                          <ClipCard
                            game={item().game}
                            clip={clip()}
                            actions={actions}
                            showGame
                            champName={champName(item().game.championId)}
                          />
                        )}
                      </Show>
                    )}
                  </For>
                </div>
              }
            >
              <div class="space-y-4">
                <For each={groups()} keyed={(group) => group.game.gameId}>
                  {(group) => (
                    <GameSection
                      group={group()}
                      actions={actions}
                      champName={champName(group().game.championId)}
                    />
                  )}
                </For>
              </div>
            </Show>
          </Show>
        </Show>
      </Show>
    </div>
  );
}
