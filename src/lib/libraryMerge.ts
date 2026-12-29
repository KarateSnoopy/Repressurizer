import type { GameDetails, OwnedGame, SteamCollection } from "./types";
import type { SteamAppIndexData } from "./steamAppIndex";

export type AppNameResolver = (appid: number) => string | null;

function placeholderName(appId: number): string {
  return `App ${appId}`;
}

export function isPlaceholderGameName(appId: number, name: string | null | undefined): boolean {
  const trimmed = String(name ?? "").trim();
  return !trimmed || trimmed === placeholderName(appId) || trimmed === `Unknown (#${appId})`;
}

export function displayNameFromDetails(
  game: OwnedGame,
  details: GameDetails | undefined,
  appIndex?: SteamAppIndexData,
  appNameResolver?: AppNameResolver,
): string {
  const detailName = details?.name?.trim();
  if (detailName && (game.is_collection_only || isPlaceholderGameName(game.appid, game.name))) {
    return detailName;
  }
  const indexedName = appIndex?.apps[game.appid]?.name?.trim();
  if (indexedName && (game.is_collection_only || isPlaceholderGameName(game.appid, game.name))) {
    return indexedName;
  }
  const cachedName = appNameResolver?.(game.appid)?.trim();
  if (cachedName && (game.is_collection_only || isPlaceholderGameName(game.appid, game.name))) {
    return cachedName;
  }
  return game.name;
}

export function mergeCollectionOnlyGames(
  games: OwnedGame[],
  collections: SteamCollection[],
  details: Record<number, GameDetails> = {},
  appIndex?: SteamAppIndexData,
  appNameResolver?: AppNameResolver,
): OwnedGame[] {
  const byId = new Map<number, OwnedGame>();
  for (const game of games) {
    byId.set(game.appid, {
      ...game,
      name: displayNameFromDetails(game, details[game.appid], appIndex, appNameResolver),
    });
  }

  for (const collection of collections) {
    for (const appId of collection.added) {
      if (!Number.isFinite(appId) || appId <= 0 || byId.has(appId)) continue;
      byId.set(appId, {
        appid: appId,
        name:
          details[appId]?.name?.trim() ||
          appIndex?.apps[appId]?.name?.trim() ||
          appNameResolver?.(appId)?.trim() ||
          placeholderName(appId),
        playtime_forever: 0,
        img_icon_url: null,
        rtime_last_played: 0,
        is_collection_only: true,
      });
    }
  }

  return [...byId.values()];
}

export interface LocalPlaytimeLike {
  appid: number;
  playtimeForever: number;
  rtimeLastPlayed: number;
}

export function applyLocalPlaytime(
  games: OwnedGame[],
  localPlaytime: readonly LocalPlaytimeLike[],
): OwnedGame[] {
  if (localPlaytime.length === 0) return games;
  const byAppId = new Map<number, LocalPlaytimeLike>();
  for (const entry of localPlaytime) {
    byAppId.set(entry.appid, entry);
  }
  return games.map((game) => {
    const local = byAppId.get(game.appid);
    if (!local) return game;
    const playtime_forever = game.playtime_forever > 0 ? game.playtime_forever : local.playtimeForever;
    const rtime_last_played = game.rtime_last_played > 0 ? game.rtime_last_played : local.rtimeLastPlayed;
    if (playtime_forever === game.playtime_forever && rtime_last_played === game.rtime_last_played) {
      return game;
    }
    return { ...game, playtime_forever, rtime_last_played };
  });
}

export interface LocalAppNameLike {
  appid: number;
  name: string;
}

export function applyLocalAppNames(
  games: OwnedGame[],
  localNames: readonly LocalAppNameLike[],
): OwnedGame[] {
  if (localNames.length === 0) return games;
  const byAppId = new Map<number, string>();
  for (const entry of localNames) {
    const trimmed = entry.name.trim();
    if (trimmed) byAppId.set(entry.appid, trimmed);
  }
  if (byAppId.size === 0) return games;
  return games.map((game) => {
    if (!isPlaceholderGameName(game.appid, game.name)) return game;
    const resolved = byAppId.get(game.appid);
    return resolved ? { ...game, name: resolved } : game;
  });
}

export function buildDateAddedMap(
  licenses: ReadonlyArray<{ appid: number; timeCreated?: number }>,
): Record<number, number> {
  const map: Record<number, number> = {};
  for (const entry of licenses) {
    if (!entry.timeCreated || entry.timeCreated <= 0) continue;
    const prev = map[entry.appid];
    if (prev == null || entry.timeCreated < prev) {
      map[entry.appid] = entry.timeCreated;
    }
  }
  return map;
}
