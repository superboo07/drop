/*
 * A thin client for the SteamGridDB API (https://www.steamgriddb.com/api/v2).
 * The API key lives in the application settings and is only ever used from
 * here, so it never reaches a browser.
 */
import { applicationSettings } from "../config/application-configuration";

const API_BASE = "https://www.steamgriddb.com/api/v2";

// SteamGridDB's own names for its kinds of art, as its URLs spell them.
export const SGDB_ASSET_TYPES = [
  "grid_p",
  "grid_l",
  "hero",
  "logo",
  "icon",
] as const;
export type SgdbAssetType = (typeof SGDB_ASSET_TYPES)[number];

export interface SgdbGame {
  id: number;
  name: string;
  release_date?: number;
  verified: boolean;
}

export interface SgdbAsset {
  id: number;
  score: number;
  style: string;
  width: number;
  height: number;
  nsfw: boolean;
  humor: boolean;
  mime: string;
  url: string;
  thumb: string;
  author: { name: string };
}

interface SgdbResponse<T> {
  success: boolean;
  data: T;
  errors?: string[];
  page?: number;
  total?: number;
  limit?: number;
}

export class SteamGridDbError extends Error {
  constructor(
    message: string,
    public statusCode: number,
  ) {
    super(message);
  }
}

// The portrait/landscape split is by dimensions; these are SteamGridDB's
// sizes for each, the same filters its Decky plugin uses.
const ASSET_QUERIES: Record<
  SgdbAssetType,
  { path: string; params: Record<string, string> }
> = {
  grid_p: {
    path: "grids",
    params: { dimensions: "600x900,342x482,660x930" },
  },
  grid_l: {
    path: "grids",
    params: { dimensions: "460x215,920x430" },
  },
  hero: { path: "heroes", params: {} },
  logo: { path: "logos", params: {} },
  icon: { path: "icons", params: {} },
};

async function apiKey(): Promise<string> {
  const key = await applicationSettings.get("steamGridDbApiKey");
  if (!key)
    throw new SteamGridDbError(
      "No SteamGridDB API key is set. Add one in Admin > Settings > General.",
      400,
    );
  return key;
}

async function request<T>(
  path: string,
  query: Record<string, string> = {},
  key?: string,
): Promise<SgdbResponse<T>> {
  const url = new URL(`${API_BASE}/${path}`);
  for (const [k, v] of Object.entries(query)) url.searchParams.set(k, v);
  try {
    return await $fetch<SgdbResponse<T>>(url.toString(), {
      headers: { Authorization: `Bearer ${key ?? (await apiKey())}` },
    });
  } catch (e) {
    const status = (e as { statusCode?: number }).statusCode;
    const errors = (e as { data?: SgdbResponse<unknown> }).data?.errors;
    if (status === 401 || status === 403)
      throw new SteamGridDbError(
        "SteamGridDB rejected the API key. Check it in Admin > Settings > General.",
        400,
      );
    if (status === 404) return { success: true, data: [] as T };
    throw new SteamGridDbError(
      `SteamGridDB request failed: ${errors?.join(", ") ?? (e as Error).message}`,
      502,
    );
  }
}

/** Checks a key works, before it's saved. */
export async function testApiKey(key: string): Promise<boolean> {
  try {
    await request("search/autocomplete/drop", {}, key);
    return true;
  } catch (e) {
    if (e instanceof SteamGridDbError && e.statusCode === 400) return false;
    throw e;
  }
}

export async function searchGames(term: string): Promise<SgdbGame[]> {
  const result = await request<SgdbGame[]>(
    `search/autocomplete/${encodeURIComponent(term)}`,
  );
  return result.data ?? [];
}

export async function gameBySteamAppId(
  appId: string,
): Promise<SgdbGame | undefined> {
  const result = await request<SgdbGame | SgdbGame[]>(
    `games/steam/${encodeURIComponent(appId)}`,
  );
  return Array.isArray(result.data) ? undefined : result.data;
}

export async function fetchAssets(
  gameId: number,
  type: SgdbAssetType,
  options: { page: number; animated: boolean; nsfw: boolean },
): Promise<{ assets: SgdbAsset[]; total: number; limit: number }> {
  const { path, params } = ASSET_QUERIES[type];
  const result = await request<SgdbAsset[]>(`${path}/game/${gameId}`, {
    ...params,
    types: options.animated ? "static,animated" : "static",
    nsfw: options.nsfw ? "any" : "false",
    humor: "any",
    page: options.page.toString(),
  });
  return {
    assets: result.data ?? [],
    total: result.total ?? result.data?.length ?? 0,
    limit: result.limit ?? 50,
  };
}

/**
 * Only SteamGridDB's own CDN is fetched from, so an import request can't be
 * pointed at an arbitrary (e.g. internal) URL.
 */
export function isSteamGridDbAssetUrl(raw: string): boolean {
  try {
    const url = new URL(raw);
    return (
      url.protocol === "https:" &&
      (url.hostname === "steamgriddb.com" ||
        url.hostname.endsWith(".steamgriddb.com")) &&
      !url.username &&
      !url.password &&
      !url.port
    );
  } catch {
    return false;
  }
}
