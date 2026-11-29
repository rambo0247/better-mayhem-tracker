import { afterEach, beforeEach, expect, test } from "bun:test";
import type { ClipInfo, RecordedGame } from "../bindings";
import { fake } from "../../test/fakeApi";
import { FAKE_API } from "../../test/parity-cases";
import { mount, settle } from "../../test/render";
import Recordings from "./Recordings";

let view: ReturnType<typeof mount> | undefined;
beforeEach(() => {
  fake.returns.set("getChampionData", FAKE_API.getChampionData);
  fake.returns.set("getRecordingStorage", { folder: "/Videos/BMT", usedBytes: 5e9 });
  fake.returns.set("getSetting", JSON.stringify({ enabled: true, maxStorageGb: 20 }));
  fake.returns.set("revealMedia", undefined);
});
afterEach(() => {
  view?.dispose();
  fake.reset();
  localStorage.clear();
});

const clip = (id: number, gameId: number, over: Partial<ClipInfo> = {}): ClipInfo => ({
  id,
  gameId,
  recordingId: null,
  startMs: id * 1000,
  endMs: id * 1000 + 30_000,
  source: "auto",
  kind: "tripleKill",
  title: `Clip ${id}`,
  favorite: false,
  hasThumbnail: true,
  sizeBytes: 1,
  createdAt: 1,
  videoOffsetMs: 0,
  ...over,
});
const game = (gameId: number, over: Partial<RecordedGame> = {}): RecordedGame => ({
  gameId,
  gameCreation: Date.UTC(2025, 8, 12, 18, 30),
  gameDuration: 1100,
  queueId: 2400,
  championId: 1,
  win: true,
  kills: 21,
  deaths: 3,
  assists: 14,
  recording: null,
  clips: [],
  ...over,
});

const LIBRARY = [
  game(10, { clips: [clip(1, 10), clip(2, 10, { kind: "ace", title: "Ace!", favorite: true })] }),
  game(11, { championId: 2, win: false, clips: [clip(3, 11)] }),
];

const text = () => view!.container.textContent ?? "";
const cards = () => [...view!.container.querySelectorAll<HTMLElement>("[data-clip-card]")];
const titled = (root: ParentNode, title: string) =>
  root.querySelector<HTMLElement>(`[title="${title}"]`)!;

async function open(games: RecordedGame[] = LIBRARY) {
  fake.returns.set("getRecordedGames", games);
  view = mount(() => <Recordings />);
  await settle();
}

test("lists each game with its clips, and the storage used of the cap", async () => {
  await open();
  expect(view!.container.querySelectorAll("[data-game-id]")).toHaveLength(2);
  expect(cards()).toHaveLength(3);
  expect(text()).toContain("VICTORY");
  expect(text()).toContain("21/3/14");
  expect(text()).toContain("3 clips across 2 games");
  expect(view!.container.querySelector("[data-testid=storage-meter]")!.textContent).toBe(
    "5.0 GB of 20 GB",
  );
  expect(cards()[0]!.querySelector("a")!.getAttribute("href")).toBe("#/recordings/10?clip=1");
});

test("nothing recorded explains how to turn recording on, linking to its settings", async () => {
  fake.returns.set("getSetting", undefined);
  await open([]);
  expect(text()).toContain("Turn on Record games in Settings");
  expect(view!.container.querySelector("a[href='#/settings?section=recording']")).not.toBeNull();
});

test("the grid view lists the clips alone, naming each one's game", async () => {
  await open();
  [...view!.container.querySelectorAll<HTMLElement>(".seg-item")]
    .find((b) => b.textContent === "Grid")!
    .click();
  await settle();
  expect(view!.container.querySelectorAll("[data-game-id]")).toHaveLength(0);
  expect(cards()).toHaveLength(3);
  expect(cards()[0]!.textContent).toContain("Win");
  expect(cards()[2]!.textContent).toContain("Loss");
});

test("the favorites filter keeps the favorite clips and the games they are in", async () => {
  await open();
  [...view!.container.querySelectorAll<HTMLElement>("button")]
    .find((b) => b.textContent?.includes("Favorites only"))!
    .click();
  await settle();
  expect(cards().map((c) => c.textContent)).toEqual([expect.stringContaining("Ace!")]);
  expect(view!.container.querySelectorAll("[data-game-id]")).toHaveLength(1);
});

test("deleting a clip asks in place, and nothing is deleted until it is confirmed", async () => {
  await open();
  const card = cards()[0]!;
  titled(card, "Delete").click();
  await settle();
  expect(cards()[0]!.textContent).toContain("Delete clip?");
  expect(fake.calls.some((c) => c.method === "deleteClip")).toBe(false);

  [...cards()[0]!.querySelectorAll("button")].find((b) => b.textContent === "Keep")!.click();
  await settle();
  expect(cards()[0]!.textContent).not.toContain("Delete clip?");

  titled(cards()[0]!, "Delete").click();
  await settle();
  fake.returns.set("getRecordedGames", [LIBRARY[1]!, game(10, { clips: [LIBRARY[0]!.clips[1]!] })]);
  [...cards()[0]!.querySelectorAll("button")].find((b) => b.textContent === "Delete")!.click();
  await settle();
  expect(fake.calls).toContainEqual({ method: "deleteClip", args: [1] });
});

test("favoriting, revealing and renaming go to the library", async () => {
  await open();
  titled(cards()[0]!, "Add to favorites").click();
  expect(fake.calls).toContainEqual({ method: "setClipFavorite", args: [1, true] });

  titled(cards()[0]!, "Show in Finder").click();
  expect(fake.calls).toContainEqual({ method: "revealMedia", args: ["clip", 1] });

  titled(cards()[0]!, "Rename").click();
  await settle();
  const input = cards()[0]!.querySelector("input")!;
  input.value = "My triple";
  input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  await settle();
  expect(fake.calls).toContainEqual({ method: "renameClip", args: [1, "My triple"] });
});

test("a game kept only as a full recording is listed with a way to watch it", async () => {
  await open([
    game(12, {
      recording: {
        id: 9,
        gameId: 12,
        videoOffsetMs: 0,
        durationMs: 1_100_000,
        sizeBytes: 1,
        width: 1920,
        height: 1080,
        fps: 60,
        createdAt: 1,
      },
    }),
  ]);
  expect(text()).toContain("No clips, only the full game.");
  expect(view!.container.querySelector("a[href='#/recordings/12']")!.textContent).toContain(
    "18:20",
  );
});
