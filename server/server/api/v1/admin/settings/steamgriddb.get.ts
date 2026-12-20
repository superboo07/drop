import aclManager from "~/server/internal/acls";
import { applicationSettings } from "~/server/internal/config/application-configuration";

// Whether a SteamGridDB API key is set. The key itself is never sent back.
export default defineEventHandler(async (h3) => {
  const allowed = await aclManager.allowSystemACL(h3, ["settings:update"]);
  if (!allowed) throw createError({ statusCode: 403 });

  return {
    configured: !!(await applicationSettings.get("steamGridDbApiKey")),
  };
});
