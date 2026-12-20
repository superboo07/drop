import aclManager from "~/server/internal/acls";
import { searchGames } from "~/server/internal/steamgriddb";
import { sgdbErrors } from "~/server/internal/steamgriddb/errors";

export default defineEventHandler(async (h3) => {
  const allowed = await aclManager.allowSystemACL(h3, [
    "game:image:steamgriddb",
  ]);
  if (!allowed) throw createError({ statusCode: 403 });

  const q = getQuery(h3).q?.toString().trim();
  if (!q) return [];

  return await sgdbErrors(() => searchGames(q));
});
