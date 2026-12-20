import { SteamGridDbError } from ".";

/** Turns a SteamGridDB failure into an HTTP error the admin UI can show. */
export async function sgdbErrors<T>(run: () => Promise<T>): Promise<T> {
  try {
    return await run();
  } catch (e) {
    if (e instanceof SteamGridDbError)
      throw createError({ statusCode: e.statusCode, statusMessage: e.message });
    throw e;
  }
}
