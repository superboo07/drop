# Upstream sync ledger

`upstream` is `Drop-OSS/drop`. Its commits are cherry-picked onto `develop` as
themselves — see "Pulling in commits from upstream" in `CLAUDE.md` for how.

This file exists because `git cherry develop upstream/develop` can't answer the
one question a sync starts with. It marks a commit `+` whenever our copy's
patch differs, which covers three different situations at once: never picked,
picked and adjusted, and deliberately left out. Everything below that `git`
can't tell apart is written down here instead.

## Last synced

`0c0f06fd` — Updated README (#558).

The next sync picks `0c0f06fd..upstream/develop`, minus anything this file
says to leave out.

## Deliberately not picked

Each of these stays out until the reason stops holding. A later upstream
commit that builds on one is judged on its own.

| Upstream | Subject | Why |
| --- | --- | --- |
| `e7a68f67` | Update lockfile | Upstream's own lockfile refresh. Our lockfile is regenerated from our manifests instead (see the dependency bumps below). |
| `99039bfe` | bump markdown-it to 14.3.3 in /desktop/main (#519) | Already there: we were on 14.3.3. |
| `0fed68be` | bump nuxt to 4.6.4 in /desktop/main (#544) | We're ahead, on 4.7.1. |
| `ec1cb195` | Fixed missing proton icon in settings (#557) | Same fix as our `b1c6d683` (the logo's path under the app's baseURL). |
| `20d4dbe9` | Hide games by tag (#547) | Not decided yet: a new feature, conflicting in `user.prisma` and touching age restrictions, where we have our own work. |
| `df908490` | Implementing Playtime Tracking (#506) | We already track playtime, in more detail and first: `9f26d793` (session ledger and sync endpoints), `6f5d1619` (cross-device, and already-paired clients), `4eda7c1e` (periodic checkpointing), `c106f3d1`. Upstream's `/api/v1/client/playtime/[gameid]/` routes would collide with our `playtime/[gameid].get.ts`. |

## Picked, but not as-is

These are applied — the `+` from `git cherry` is expected, not a to-do.

| Upstream | Ours | What changed |
| --- | --- | --- |
| `d2df0466` | `8e5aecf4` | Fix devcontainer (#482). |
| `3b740630` | `a7253b0f` | Update actions (#483). |
| `6c367171` | `b6844a85` | Dropped upstream's `20260726041152` age-rating migration: ours, `20260725000000_repair_age_rating_schema`, already does it. Kept the object-storage stream-leak fixes and the Quadlet template. |
| `31508e23` | `f4518d0f` | Dropped `server/rules/no-prisma-delete.mjs`, which nothing imports — both eslint configs load our `.mts`. Kept our `invokeWithTimeout` and our uninitialised declarations (eslint `no-useless-assignment`, from `5741ce5d`) while taking upstream's IGDB null-safety fix, and merged upstream's "copy out of the cache entry before streaming" into our stale-context rebuild in `torrential`. |
| `0f426f92` | `672accdc` | Kept our dependency versions and lockfiles, which are ahead of upstream's and carry the audit work from `5741ce5d` and `ffda1154`; took `astro` and `next`, which upstream had newer. Kept `allowBuilds` (pnpm 12's name) over the `onlyBuiltDependencies` it replaced. |
| `987b7519` | `a4f4c04c` | zod bump: took the `sites/promo/package.json` change and regenerated our lockfile from it (`pnpm install --lockfile-only`) instead of taking upstream's. Resolves zod 4.6.7, and the docs site's older 4.4.3 is gone with it. |
| `1455e082` | `49baaccc` | next 15.5.29 (critical image-optimizer RCE and others fixed): same, lockfile regenerated from ours. |
| `a3042006` | `a64f368d` | astro: same, lockfile regenerated from ours; resolves 7.5.1, the newest the `^7.4.7` range allows. |
| `46aeb8a5` | `d1be5a0b` | pnpm from npm instead of corepack, merged into our layer-ordered base stage: still only `package.json` copied there, plus a `pnpm --version` check; our `.dockerignore` already had the rest, so only `/.pnpm-store` came in. Comments on the runtime stage's npm removal updated. Verified on node:lts = Node 26.15.0. |
| `c7735621` | `ef6b503c` | LaunchBox provider: `server/package.json` keeps our `micromark-util-sanitize-uri` beside upstream's `node-stream-zip` and `saxy`; lockfile regenerated from ours. Its migration (`20261102000000`) sorts before our `20261214000000`, which `migrate deploy` doesn't mind. Its fixes `99eac72f` and `bd96732e` applied as-is. |
| `0c0f06fd` | `623a26e9` | Took upstream's README restyle and kept our fork notice, moved to just below the badges. |
