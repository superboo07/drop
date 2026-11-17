<template>
  <ModalTemplate v-model="open" size-class="sm:max-w-2xl">
    <template #default>
      <div v-if="current" class="flex items-start gap-4">
        <span
          class="grid size-10 shrink-0 place-items-center rounded-full bg-orange-500/15 text-orange-400"
        >
          <ExclamationTriangleIcon class="size-6" />
        </span>
        <div class="min-w-0">
          <h3 class="text-lg font-semibold text-zinc-100">
            Uninstall {{ current.gameName }}
          </h3>
          <p class="mt-1 text-sm text-zinc-400">
            {{ fileCount }} changed since Drop installed
            {{ current.files.length === 1 ? "it" : "them" }}. Tick the ones you
            want to keep: they stay in
            <span class="break-all font-mono text-zinc-300">{{
              current.installDir
            }}</span
            >. Everything else Drop installed is deleted.
          </p>
        </div>
      </div>

      <KeepFilesList
        v-if="current"
        v-model="keep"
        :files="files"
        kept-label="Kept"
        dropped-label="Deleted"
        drop-all-label="Delete all"
        dropping-word="Deleting"
        danger
      />

      <p v-if="error" class="text-sm text-red-400">{{ error }}</p>
    </template>
    <template #buttons>
      <LoadingButton
        :loading="submitting"
        class="w-full sm:w-auto !bg-red-600 hover:!bg-red-500"
        @click="submit"
      >
        Uninstall
      </LoadingButton>
      <button
        type="button"
        class="mt-3 inline-flex w-full justify-center rounded-md bg-zinc-900 px-3 py-2 text-sm font-semibold text-zinc-100 ring-1 ring-inset ring-zinc-700 hover:bg-zinc-950 sm:mt-0 sm:w-auto"
        @click="cancel"
      >
        Cancel
      </button>
    </template>
  </ModalTemplate>
</template>

<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { ExclamationTriangleIcon } from "@heroicons/vue/24/outline";
import type { DownloadableMetadata } from "~/types";
import type { KeepFile } from "~/components/KeepFilesList.vue";

type UninstallFile = {
  path: string;
  kind: "Changed" | "Unverified";
  details: { size: number | null; modifiedMs: number | null };
};
type PendingUninstall = {
  meta: DownloadableMetadata;
  gameName: string;
  installDir: string;
  files: UninstallFile[];
};

// Uninstalls waiting on the player, oldest first; one is shown at a time.
const pending = ref<PendingUninstall[]>([]);
const current = computed(() => pending.value[0]);
// Path -> keep it. Everything starts kept.
const keep = ref<Record<string, boolean>>({});
const submitting = ref(false);
const error = ref<string | undefined>();

// Only closed by answering or cancelling: dismissing would leave the
// uninstall waiting with nothing on screen.
const open = computed({
  get: () => current.value !== undefined,
  set: () => {},
});

const fileCount = computed(() => {
  const n = current.value?.files.length ?? 0;
  return `${n} ${n === 1 ? "file" : "files"}`;
});

const files = computed<KeepFile[]>(() =>
  (current.value?.files ?? []).map((file) => ({
    path: file.path,
    ...file.details,
    ...(file.kind === "Unverified" ? { note: "Couldn't be checked" } : {}),
  })),
);

watch(
  current,
  (entry) => {
    keep.value = Object.fromEntries(
      (entry?.files ?? []).map((f) => [f.path, true]),
    );
    error.value = undefined;
  },
  { immediate: true },
);

function add(entry: PendingUninstall) {
  pending.value = [
    ...pending.value.filter((p) => p.meta.id !== entry.meta.id),
    entry,
  ];
}

function remove(gameId: string) {
  pending.value = pending.value.filter((p) => p.meta.id !== gameId);
}

async function submit() {
  if (!current.value) return;
  submitting.value = true;
  error.value = undefined;
  const gameId = current.value.meta.id;
  try {
    await invoke("resolve_uninstall_choices", {
      gameId,
      delete: current.value.files
        .filter((f) => !keep.value[f.path])
        .map((f) => f.path),
    });
    remove(gameId);
  } catch (e) {
    error.value = String(e);
  } finally {
    submitting.value = false;
  }
}

async function cancel() {
  if (!current.value) return;
  const gameId = current.value.meta.id;
  try {
    await invoke("cancel_uninstall", { gameId });
  } catch (e) {
    console.error("failed to cancel uninstall", e);
  } finally {
    remove(gameId);
  }
}

listen("uninstall_file_choices", (event) => {
  add(event.payload as PendingUninstall);
});
listen("uninstall_file_choices_cleared", (event) => {
  remove(event.payload as string);
});

onMounted(async () => {
  try {
    const existing = await invoke<PendingUninstall[]>(
      "fetch_uninstall_choices",
    );
    existing.forEach(add);
  } catch (e) {
    console.error("failed to fetch pending uninstall choices", e);
  }
});
</script>
