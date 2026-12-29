import { describe, expect, it } from "vitest";
import {
  applyLocalAppNames,
  applyLocalPlaytime,
  isPlaceholderGameName,
  mergeCollectionOnlyGames,
} from "./libraryMerge";
import type { GameDetails, OwnedGame, SteamCollection } from "./types";

const baseGame: OwnedGame = {
  appid: 10,
  name: "Existing Game",
  playtime_forever: 60,
  img_icon_url: null,
  rtime_last_played: 0,
};

const collection: SteamCollection = {
  id: "rpg",
  key: "user-collections.rpg",
  name: "RPG",
  added: [10, 39140],
  removed: [],
  timestamp: 1,
  is_deleted: false,
  is_dynamic: false,
};

const ff7Details: GameDetails = {
  app_id: 39140,
  name: "FINAL FANTASY VII",
  genres: ["RPG"],
  categories: [],
  release_date: "Jul 24, 2013",
  metacritic_score: null,
  developers: [],
  publishers: [],
  supported_languages: [],
  platforms: { windows: true, mac: false, linux: false },
  header_image: null,
  capsule_image: null,
  price_initial: null,
  price_final: null,
  price_currency: null,
  is_free: false,
};

describe("libraryMerge", () => {
  it("adds collection-only placeholder games for appids missing from the Web API library", () => {
    const merged = mergeCollectionOnlyGames([baseGame], [collection]);

    expect(merged).toHaveLength(2);
    expect(merged.find((g) => g.appid === 39140)).toMatchObject({
      appid: 39140,
      name: "App 39140",
      is_collection_only: true,
    });
  });

  it("uses cached details to name collection-only games", () => {
    const merged = mergeCollectionOnlyGames([baseGame], [collection], { 39140: ff7Details });

    expect(merged.find((g) => g.appid === 39140)?.name).toBe("FINAL FANTASY VII");
  });

  it("uses the Steam app index to name collection-only games when details are missing", () => {
    const merged = mergeCollectionOnlyGames([baseGame], [collection], {}, {
      version: 1,
      fetchedAt: Date.now(),
      apps: {
        39140: { appid: 39140, name: "FINAL FANTASY VII" },
      },
    });

    expect(merged.find((g) => g.appid === 39140)?.name).toBe("FINAL FANTASY VII");
  });

  it("uses local name overrides when details and app index are missing", () => {
    const merged = mergeCollectionOnlyGames(
      [baseGame],
      [collection],
      {},
      undefined,
      (appId) => appId === 39140 ? "FINAL FANTASY VII" : null
    );

    expect(merged.find((g) => g.appid === 39140)?.name).toBe("FINAL FANTASY VII");
  });

  it("recognizes placeholder names", () => {
    expect(isPlaceholderGameName(39140, "App 39140")).toBe(true);
    expect(isPlaceholderGameName(39140, "Unknown (#39140)")).toBe(true);
    expect(isPlaceholderGameName(39140, "FINAL FANTASY VII")).toBe(false);
  });

  it("applies localconfig playtime only when game playtime or last played is missing", () => {
    const localOnly: OwnedGame = {
      appid: 3135530,
      name: "Finn Dorset's Institute For Livestock Replication",
      playtime_forever: 0,
      img_icon_url: null,
      rtime_last_played: 0,
      is_collection_only: true,
    };
    const updated = applyLocalPlaytime(
      [baseGame, localOnly],
      [
        { appid: 632470, playtimeForever: 999, rtimeLastPlayed: 999 },
        { appid: 3135530, playtimeForever: 2520, rtimeLastPlayed: 1735400000 },
      ]
    );
    expect(updated[0].playtime_forever).toBe(60);
    expect(updated[1].playtime_forever).toBe(2520);
    expect(updated[1].rtime_last_played).toBe(1735400000);
  });

  it("replaces placeholder app names from local Steam metadata", () => {
    const placeholder: OwnedGame = {
      appid: 1368430,
      name: "App 1368430",
      playtime_forever: 0,
      img_icon_url: null,
      rtime_last_played: 0,
      is_collection_only: true,
    };
    const updated = applyLocalAppNames(
      [baseGame, placeholder],
      [
        { appid: 632470, name: "Should Not Override" },
        { appid: 1368430, name: "Some Local Game" },
      ]
    );
    expect(updated[0].name).toBe("Existing Game");
    expect(updated[1].name).toBe("Some Local Game");
  });
});
