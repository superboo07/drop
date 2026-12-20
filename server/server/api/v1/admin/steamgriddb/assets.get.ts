import aclManager from "~/server/internal/acls";
import {
  fetchAssets,
  SGDB_ASSET_TYPES,
  type SgdbAssetType,
} from "~/server/internal/steamgriddb";
import { sgdbErrors } from "~/server/internal/steamgriddb/errors";

export default defineEventHandler(async (h3) => {
  const allowed = await aclManager.allowSystemACL(h3, [
    "game:image:steamgriddb",
  ]);
  if (!allowed) throw createError({ statusCode: 403 });

  const query = getQuery(h3);
  const gameId = parseInt(query.game?.toString() ?? "");
  const type = query.type?.toString() as SgdbAssetType;
  const page = parseInt(query.page?.toString() ?? "0") || 0;
  if (!Number.isFinite(gameId) || !SGDB_ASSET_TYPES.includes(type))
    throw createError({
      statusCode: 400,
      statusMessage: "Needs a SteamGridDB game ID and an asset type.",
    });

  return await sgdbErrors(() =>
    fetchAssets(gameId, type, {
      page,
      animated: query.animated === "true",
      nsfw: query.nsfw === "true",
    }),
  );
});
