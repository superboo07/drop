import { type } from "arktype";
import aclManager from "~/server/internal/acls";
import prisma from "~/server/internal/db/database";
import { readDropValidatedBody, throwingArktype } from "~/server/arktype";
import { ObjectTransactionalHandler } from "~/server/internal/objects/transactional";
import { isSteamGridDbAssetUrl } from "~/server/internal/steamgriddb";

const ImportSteamGridDbAsset = type({
  url: "string",
  // What to use it as straight away, besides adding it to the library.
  "role?": "'cover' | 'banner' | 'hero' | 'logo' | 'icon'",
}).configure(throwingArktype);

const ROLE_FIELDS = {
  cover: "mCoverObjectId",
  banner: "mBannerObjectId",
  hero: "mHeroObjectId",
  logo: "mLogoObjectId",
  icon: "mIconObjectId",
} as const;

export default defineEventHandler<{
  body: typeof ImportSteamGridDbAsset.infer;
}>(async (h3) => {
  const allowed = await aclManager.allowSystemACL(h3, [
    "game:image:steamgriddb",
  ]);
  if (!allowed) throw createError({ statusCode: 403 });

  const gameId = getRouterParam(h3, "id")!;
  const body = await readDropValidatedBody(h3, ImportSteamGridDbAsset);

  if (!isSteamGridDbAssetUrl(body.url))
    throw createError({
      statusCode: 400,
      statusMessage: "Only images from SteamGridDB can be imported.",
    });

  const hasGame = (await prisma.game.count({ where: { id: gameId } })) != 0;
  if (!hasGame)
    throw createError({ statusCode: 404, statusMessage: "Game not found" });

  // Same permissions as an uploaded image.
  const [register, pull] = new ObjectTransactionalHandler().new({}, [
    "internal:read",
  ]);
  const objectId = register(body.url);
  try {
    await pull();
  } catch (e) {
    throw createError({
      statusCode: 502,
      statusMessage: `Couldn't download the image from SteamGridDB: ${(e as Error).message}`,
    });
  }

  const result = (
    await prisma.game.updateManyAndReturn({
      where: { id: gameId },
      data: {
        mImageLibraryObjectIds: { push: objectId },
        ...(body.role ? { [ROLE_FIELDS[body.role]]: objectId } : {}),
      },
    })
  ).at(0);
  if (!result)
    throw createError({ statusCode: 404, statusMessage: "Game not found" });

  return result;
});
