<template>
  <ModalTemplate v-model="open" size-class="sm:max-w-[90vw]">
    <template #default>
      <div class="space-y-4">
        <div>
          <h3 class="text-base font-semibold font-display text-zinc-100">
            {{ $t("library.admin.game.steamGridDb.title") }}
          </h3>
          <p class="mt-1 text-sm text-zinc-400">
            {{ $t("library.admin.game.steamGridDb.description") }}
          </p>
        </div>

        <div v-if="loadingMatch" class="text-sm text-zinc-400">
          {{ $t("library.admin.game.steamGridDb.loading") }}
        </div>
        <div v-else-if="!configured" class="text-sm text-zinc-300">
          <i18n-t
            keypath="library.admin.game.steamGridDb.noKey"
            tag="p"
            scope="global"
          >
            <template #settings>
              <NuxtLink
                to="/admin/settings"
                class="text-blue-400 hover:text-blue-300"
                >{{ $t("library.admin.game.steamGridDb.settings") }}</NuxtLink
              >
            </template>
          </i18n-t>
        </div>
        <template v-else>
          <!-- Which SteamGridDB game this is -->
          <form
            class="flex flex-wrap items-end gap-3"
            @submit.prevent="() => search()"
          >
            <div class="grow max-w-md">
              <label
                for="sgdbSearch"
                class="block text-sm/6 font-medium text-zinc-100"
                >{{ $t("library.admin.game.steamGridDb.game") }}</label
              >
              <input
                id="sgdbSearch"
                v-model="query"
                type="text"
                class="mt-1 block w-full rounded-md bg-zinc-800 px-3 py-1.5 text-sm text-zinc-100 outline outline-1 -outline-offset-1 outline-zinc-700 placeholder:text-zinc-400 focus:outline-2 focus:-outline-offset-2 focus:outline-blue-600"
              />
            </div>
            <button
              type="submit"
              class="rounded-md bg-zinc-700 px-3 py-1.5 text-sm font-semibold text-white hover:bg-zinc-600"
            >
              {{ $t("library.admin.game.steamGridDb.search") }}
            </button>
            <select
              v-if="results.length > 0"
              v-model="selectedGameId"
              class="rounded-md bg-zinc-800 px-3 py-1.5 text-sm text-zinc-100 outline outline-1 -outline-offset-1 outline-zinc-700"
            >
              <option
                v-for="result in results"
                :key="result.id"
                :value="result.id"
              >
                {{ result.name
                }}{{
                  result.release_date
                    ? ` (${new Date(result.release_date * 1000).getFullYear()})`
                    : ""
                }}
              </option>
            </select>
            <span v-else class="text-sm text-zinc-400">
              {{ $t("library.admin.game.steamGridDb.noGames") }}
            </span>
          </form>

          <!-- Kind of art, and filters -->
          <div class="flex flex-wrap items-center gap-2">
            <button
              v-for="tab in tabs"
              :key="tab.type"
              type="button"
              :class="[
                'rounded-md px-3 py-1.5 text-sm font-semibold',
                tab.type === assetType
                  ? 'bg-blue-600 text-white'
                  : 'bg-zinc-800 text-zinc-300 hover:bg-zinc-700',
              ]"
              @click="() => (assetType = tab.type)"
            >
              {{ tab.label() }}
            </button>
            <label class="ml-4 flex items-center gap-1 text-sm text-zinc-300">
              <input v-model="animated" type="checkbox" />
              {{ $t("library.admin.game.steamGridDb.animated") }}
            </label>
            <label class="flex items-center gap-1 text-sm text-zinc-300">
              <input v-model="nsfw" type="checkbox" />
              {{ $t("library.admin.game.steamGridDb.nsfw") }}
            </label>
          </div>

          <div
            v-if="error"
            class="rounded-md bg-red-900/40 px-3 py-2 text-sm text-red-200"
          >
            {{ error }}
          </div>

          <div
            class="grid gap-4 max-h-[60vh] overflow-y-auto p-1"
            :class="gridClass"
          >
            <div
              v-for="asset in assets"
              :key="asset.id"
              class="group relative flex flex-col bg-zinc-950/40 rounded-md overflow-hidden"
            >
              <div
                class="flex grow items-center justify-center"
                :class="
                  assetType === 'logo' || assetType === 'icon'
                    ? 'bg-[repeating-conic-gradient(#27272a_0%_25%,#18181b_0%_50%)] bg-[length:16px_16px] p-2'
                    : ''
                "
              >
                <img
                  :src="asset.thumb"
                  loading="lazy"
                  class="max-h-64 w-full object-contain"
                />
              </div>
              <div
                class="flex items-center justify-between px-2 py-1 text-xs text-zinc-400"
              >
                <span class="truncate">{{ asset.author.name }}</span>
                <span>{{ dimensions(asset) }}</span>
              </div>
              <div
                class="transition-all lg:opacity-0 lg:group-hover:opacity-100 absolute inset-0 flex flex-col items-center justify-center gap-y-2 bg-zinc-950/70"
              >
                <span
                  v-if="imported.has(asset.url)"
                  class="rounded-full bg-green-900 px-2 py-1 text-xs font-medium text-green-100"
                  >{{ $t("library.admin.game.steamGridDb.imported") }}</span
                >
                <template v-else-if="importing.has(asset.url)">
                  <span class="text-sm text-zinc-200">{{
                    $t("library.admin.game.steamGridDb.importing")
                  }}</span>
                </template>
                <template v-else>
                  <button
                    type="button"
                    class="rounded-md bg-blue-600 px-2 py-1 text-sm font-semibold text-white hover:bg-blue-500"
                    @click="() => importAsset(asset, currentTab.role)"
                  >
                    {{ currentTab.setLabel() }}
                  </button>
                  <button
                    type="button"
                    class="rounded-md bg-zinc-700 px-2 py-1 text-sm font-semibold text-white hover:bg-zinc-600"
                    @click="() => importAsset(asset)"
                  >
                    {{ $t("library.admin.game.steamGridDb.addToLibrary") }}
                  </button>
                </template>
              </div>
            </div>
            <div
              v-if="!loadingAssets && assets.length === 0 && selectedGameId"
              class="col-span-full text-sm text-zinc-400"
            >
              {{ $t("library.admin.game.steamGridDb.noAssets") }}
            </div>
          </div>
          <div class="flex justify-center">
            <LoadingButton
              v-if="hasMore"
              type="button"
              :loading="loadingAssets"
              @click="() => loadAssets(page + 1)"
            >
              {{ $t("library.admin.game.steamGridDb.loadMore") }}
            </LoadingButton>
            <span v-else-if="loadingAssets" class="text-sm text-zinc-400">
              {{ $t("library.admin.game.steamGridDb.loading") }}
            </span>
          </div>
        </template>
      </div>
    </template>
    <template #buttons>
      <button
        type="button"
        class="mt-3 inline-flex w-full justify-center rounded-md bg-zinc-900 px-3 py-2 text-sm font-semibold text-zinc-100 shadow-sm ring-1 ring-inset ring-zinc-700 hover:bg-zinc-950 sm:mt-0 sm:w-auto"
        @click="open = false"
      >
        {{ $t("common.close") }}
      </button>
    </template>
  </ModalTemplate>
</template>

<script setup lang="ts">
import type { FetchError } from "ofetch";
import type { GameModel } from "~/prisma/client/models";
import type {
  SgdbAsset,
  SgdbAssetType,
  SgdbGame,
} from "~/server/internal/steamgriddb";

type Role = "cover" | "banner" | "hero" | "logo" | "icon";

const props = defineProps<{ gameId: string; gameName: string }>();
const open = defineModel<boolean>({ required: true });
const emit = defineEmits<{ imported: [game: GameModel] }>();

const { t } = useI18n();

// Each SteamGridDB kind maps to the Drop image it's made for.
const tabs: Array<{
  type: SgdbAssetType;
  role: Role;
  label: () => string;
  setLabel: () => string;
}> = [
  {
    type: "grid_p",
    role: "cover",
    label: () => t("library.admin.game.steamGridDb.grid_p"),
    setLabel: () => t("library.admin.game.steamGridDb.setCover"),
  },
  {
    type: "grid_l",
    role: "banner",
    label: () => t("library.admin.game.steamGridDb.grid_l"),
    setLabel: () => t("library.admin.game.steamGridDb.setBanner"),
  },
  {
    type: "hero",
    role: "hero",
    label: () => t("library.admin.game.steamGridDb.hero"),
    setLabel: () => t("library.admin.game.steamGridDb.setHero"),
  },
  {
    type: "logo",
    role: "logo",
    label: () => t("library.admin.game.steamGridDb.logo"),
    setLabel: () => t("library.admin.game.steamGridDb.setLogo"),
  },
  {
    type: "icon",
    role: "icon",
    label: () => t("library.admin.game.steamGridDb.icon"),
    setLabel: () => t("library.admin.game.steamGridDb.setIcon"),
  },
];

const assetType = ref<SgdbAssetType>("grid_p");
const currentTab = computed(
  () => tabs.find((tab) => tab.type === assetType.value)!,
);
const gridClass = computed(() => {
  switch (assetType.value) {
    case "grid_p":
      return "grid-cols-3 md:grid-cols-5 xl:grid-cols-6";
    case "icon":
      return "grid-cols-4 md:grid-cols-8";
    case "logo":
      return "grid-cols-2 md:grid-cols-4";
    default:
      return "grid-cols-1 md:grid-cols-2 xl:grid-cols-3";
  }
});

const configured = ref(false);
const loadingMatch = ref(false);
const query = ref(props.gameName);
const results = ref<SgdbGame[]>([]);
const selectedGameId = ref<number | undefined>();

const animated = ref(false);
const nsfw = ref(false);
const assets = ref<SgdbAsset[]>([]);
const page = ref(0);
const hasMore = ref(false);
const loadingAssets = ref(false);
const error = ref<string | undefined>();

const importing = ref(new Set<string>());
const imported = ref(new Set<string>());

const dimensions = (asset: SgdbAsset) => `${asset.width}×${asset.height}`;

function errorMessage(e: unknown) {
  return (
    (e as FetchError)?.statusMessage ??
    (e as Error)?.message ??
    t("errors.unknown")
  );
}

async function findMatch() {
  loadingMatch.value = true;
  error.value = undefined;
  try {
    const result = await $dropFetch(`/api/v1/admin/game/:id/steamgriddb`, {
      params: { id: props.gameId },
    });
    configured.value = result.configured;
    results.value = result.results;
    // The match may not be among the name results (an app ID lookup).
    if (
      result.match &&
      !results.value.some((game) => game.id === result.match!.id)
    )
      results.value.unshift(result.match);
    selectedGameId.value = result.match?.id;
  } catch (e) {
    configured.value = true;
    error.value = errorMessage(e);
  }
  loadingMatch.value = false;
}

async function search() {
  error.value = undefined;
  try {
    results.value = await $dropFetch<SgdbGame[]>(
      "/api/v1/admin/steamgriddb/search",
      {
        query: { q: query.value },
      },
    );
    selectedGameId.value = results.value.at(0)?.id;
  } catch (e) {
    error.value = errorMessage(e);
  }
}

// Bumped on every new listing, so a slow earlier response can't land in a
// newer one.
let listing = 0;
async function loadAssets(nextPage: number) {
  if (!selectedGameId.value) {
    assets.value = [];
    hasMore.value = false;
    return;
  }
  const current = nextPage === 0 ? ++listing : listing;
  if (nextPage === 0) assets.value = [];
  loadingAssets.value = true;
  error.value = undefined;
  try {
    const result = await $dropFetch("/api/v1/admin/steamgriddb/assets", {
      query: {
        game: selectedGameId.value,
        type: assetType.value,
        page: nextPage,
        animated: animated.value,
        nsfw: nsfw.value,
      },
    });
    if (current !== listing) return;
    assets.value.push(...result.assets);
    page.value = nextPage;
    hasMore.value = assets.value.length < result.total;
  } catch (e) {
    if (current === listing) error.value = errorMessage(e);
  }
  if (current === listing) loadingAssets.value = false;
}

async function importAsset(asset: SgdbAsset, role?: Role) {
  importing.value.add(asset.url);
  error.value = undefined;
  try {
    const game = await $dropFetch(`/api/v1/admin/game/:id/steamgriddb`, {
      method: "POST",
      params: { id: props.gameId },
      body: { url: asset.url, role },
    });
    imported.value.add(asset.url);
    emit("imported", game as unknown as GameModel);
  } catch (e) {
    error.value = errorMessage(e);
  }
  importing.value.delete(asset.url);
}

watch([selectedGameId, assetType, animated, nsfw], () => loadAssets(0));

// Only talk to SteamGridDB once the picker is actually opened.
watch(
  open,
  async (isOpen) => {
    if (isOpen && results.value.length === 0 && !loadingMatch.value) {
      await findMatch();
    }
  },
  { immediate: true },
);
</script>
