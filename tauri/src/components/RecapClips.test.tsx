import { afterEach, expect, test } from "bun:test";
import type { ClipInfo } from "../bindings";
import { fake } from "../../test/fakeApi";
import { mount, settle } from "../../test/render";
import RecapClips from "./RecapClips";

let view: ReturnType<typeof mount> | undefined;
afterEach(() => {
  view?.dispose();
  fake.reset();
});

const clip = (id: number, over: Partial<ClipInfo> = {}): ClipInfo => ({
  id,
  gameId: 42,
  recordingId: null,
  startMs: 1000,
  endMs: 31_000,
  source: "auto",
  kind: "tripleKill",
  title: "Triple kill",
  favorite: false,
  hasThumbnail: true,
  sizeBytes: 1,
  createdAt: 1,
  videoOffsetMs: 0,
  ...over,
});
const media = (clips: ClipInfo[]) => ({
  gameId: 42,
  recording: null,
  clips,
});

test("a game with no clips draws nothing", async () => {
  fake.returns.set("getGameMedia", media([]));
  view = mount(() => <RecapClips gameId={42} />);
  await settle();
  expect(view.container.querySelector("[data-testid=recap-clips]")).toBeNull();
  expect(view.container.textContent).toBe("");
});

test("the clips saved show as a strip of thumbnails that open the viewer", async () => {
  fake.returns.set("getGameMedia", media([clip(5), clip(6, { kind: "ace", title: "Ace" })]));
  view = mount(() => <RecapClips gameId={42} />);
  await settle();
  expect(fake.calls).toContainEqual({ method: "getGameMedia", args: [42] });
  expect(view.container.textContent).toContain("2 clips saved");
  const links = [...view.container.querySelectorAll("[data-testid=recap-clips] a")];
  expect(links.map((a) => a.getAttribute("href"))).toEqual([
    "#/recordings/42?clip=5",
    "#/recordings/42?clip=6",
  ]);
  expect(links[0]!.querySelector("img")!.getAttribute("src")).toBe("asset://media/thumb/5");
});

test("clips that land after the recap opened fill the strip in", async () => {
  fake.returns.set("getGameMedia", media([]));
  view = mount(() => <RecapClips gameId={42} />);
  await settle();
  expect(view.container.textContent).toBe("");
  fake.returns.set("getGameMedia", media([clip(5)]));
  fake.emit("onRecordingReady", 41);
  await settle();
  expect(view.container.textContent).toBe("");
  fake.emit("onRecordingReady", 42);
  await settle();
  expect(view.container.textContent).toContain("1 clip saved");
});
