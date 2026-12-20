import aclManager from "~/server/internal/acls";
import prisma from "~/server/internal/db/database";
import { applicationSettings } from "~/server/internal/config/application-configuration";
import {
  gameBySteamAppId,
  searchGames,
  type SgdbGame,
} from "~/server/internal/steamgriddb";
import { sgdbErrors } from "~/server/internal/steamgriddb/errors";

// The SteamGridDB game this Drop game most likely is: exact by app ID when
// its metadata came from Steam, otherwise the best name match.
export default defineEventHandler(async (h3) => {
  const allowed = await aclManager.allowSystemACL(h3, [
    "game:image:steamgriddb",
  ]);
  if (!allowed) throw createError({ statusCode: 403 });

  const gameId = getRouterParam(h3, "id")!;
  const game = await prisma.game.findUnique({
    where: { id: gameId },
    select: { mName: true, metadataSource: true, metadataId: true },
  });
  if (!game)
    throw createError({ statusCode: 404, statusMessage: "Game not found" });

  if (!(await applicationSettings.get("steamGridDbApiKey")))
    return { configured: false, match: undefined, results: [] };

  return await sgdbErrors(async () => {
    let match: SgdbGame | undefined;
    if (game.metadataSource === "Steam")
      match = await gameBySteamAppId(game.metadataId);
    const results = await searchGames(game.mName);
    match ??= results.at(0);
    return { configured: true, match, results };
  });
});
