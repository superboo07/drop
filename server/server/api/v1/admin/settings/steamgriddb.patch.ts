import { type } from "arktype";
import aclManager from "~/server/internal/acls";
import { readDropValidatedBody, throwingArktype } from "~/server/arktype";
import { applicationSettings } from "~/server/internal/config/application-configuration";
import { testApiKey } from "~/server/internal/steamgriddb";

const UpdateSteamGridDb = type({
  // An empty string removes the key.
  apiKey: "string",
}).configure(throwingArktype);

export default defineEventHandler<{ body: typeof UpdateSteamGridDb.infer }>(
  async (h3) => {
    const allowed = await aclManager.allowSystemACL(h3, ["settings:update"]);
    if (!allowed) throw createError({ statusCode: 403 });

    const body = await readDropValidatedBody(h3, UpdateSteamGridDb);
    const apiKey = body.apiKey.trim();

    if (apiKey && !(await testApiKey(apiKey)))
      throw createError({
        statusCode: 400,
        statusMessage: "SteamGridDB didn't accept that API key.",
      });

    await applicationSettings.set("steamGridDbApiKey", apiKey || null);
    return { configured: !!apiKey };
  },
);
