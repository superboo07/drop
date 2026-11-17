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
            {{ current.reinstall ? "Reinstall" : "Update" }}
            {{ current.gameName }}
          </h3>
          <p v-if="current.reinstall" class="mt-1 text-sm text-zinc-400">
            {{ fileCount }} changed since Drop installed
            {{ current.conflicts.length === 1 ? "it" : "them" }}. Tick the ones
            you want to keep. The rest are replaced with the original files.
          </p>
          <p v-else class="mt-1 text-sm text-zinc-400">
            You've changed {{ fileCount }} that this update also changes or
            removes. Tick the ones you want to keep. Files you keep may not
            work with the new version.
          </p>
        </div>
      </div>

      <KeepFilesList
        v-if="current"
        v-model="keep"
        :files="files"
        kept-label="Kept as is"
        :dropped-label="current.reinstall ? 'Restored' : 'Replaced'"
        :drop-all-label="current.reinstall ? 'Restore all' : 'Replace all'"
        :dropping-word="current.reinstall ? 'Restoring' : 'Replacing'"
      />

      <p v-if="error" class="text-sm text-red-400">{{ error }}</p>
    </template>
    <template #buttons>
      <LoadingButton
        :loading="submitting"
        class="w-full sm:w-auto"
        @click="submit"
      >
        {{ current?.reinstall ? "Reinstall" : "Continue" }}
      </LoadingButton>
      <button
        type="button"
        class="mt-3 inline-flex w-full justify-center rounded-md bg-zinc-900 px-3 py-2 text-sm font-semibold text-zinc-100 ring-1 ring-inset ring-zinc-700 hover:bg-zinc-950 sm:mt-0 sm:w-auto"
        @click="cancelDownload"
      >
        {{ current?.reinstall ? "Cancel reinstall" : "Cancel update" }}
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

type Choice = "Overwrite" | "Keep";
type FileConflict = { path: string; kind: "Changed" | "Removed" };
type FileDetails = { size: number | null; modifiedMs: number | null };
type PendingConflicts = {
  meta: DownloadableMetadata;
  gameName: string;
  reinstall: boolean;
  conflicts: FileConflict[];
  details: Record<string, FileDetails>;
};

// Downloads waiting on the player, oldest first; one is shown at a time.
const pending = ref<PendingConflicts[]>([]);
const current = computed(() => pending.value[0]);
// Path -> keep the player's copy. Everything starts kept.
const keep = ref<Record<string, boolean>>({});
const submitting = ref(false);
const error = ref<string | undefined>();

// Only closed by answering or cancelling: dismissing would leave the
// download waiting with nothing on screen.
const open = computed({
  get: () => current.value !== undefined,
  set: () => {},
});

const fileCount = computed(() => {
  const n = current.value?.conflicts.length ?? 0;
  return `${n} ${n === 1 ? "file" : "files"}`;
});

const files = computed<KeepFile[]>(() =>
  (current.value?.conflicts ?? []).map((conflict) => ({
    path: conflict.path,
    ...current.value?.details[conflict.path],
    ...(conflict.kind === "Removed"
      ? { note: "Not in this version", droppedLabel: "Deleted" }
      : {}),
  })),
);

function add(entry: PendingConflicts) {
  pending.value = [
    ...pending.value.filter((p) => p.meta.id !== entry.meta.id),
    entry,
  ];
}

function remove(gameId: string) {
  pending.value = pending.value.filter((p) => p.meta.id !== gameId);
}

watch(
  current,
  (entry) => {
    keep.value = Object.fromEntries(
      (entry?.conflicts ?? []).map((c) => [c.path, true]),
    );
    error.value = undefined;
  },
  { immediate: true },
);

async function submit() {
  if (!current.value) return;
  submitting.value = true;
  error.value = undefined;
  try {
    const choices: Record<string, Choice> = Object.fromEntries(
      current.value.conflicts.map((c) => [
        c.path,
        keep.value[c.path] ? "Keep" : "Overwrite",
      ]),
    );
    await invoke("resolve_file_conflicts", {
      gameId: current.value.meta.id,
      choices,
    });
    remove(current.value.meta.id);
  } catch (e) {
    error.value = String(e);
  } finally {
    submitting.value = false;
  }
}

async function cancelDownload() {
  if (!current.value) return;
  const meta = current.value.meta;
  try {
    await invoke("cancel_game", { meta });
  } finally {
    remove(meta.id);
  }
}

listen("download_file_conflicts", (event) => {
  add(event.payload as PendingConflicts);
});
listen("download_file_conflicts_cleared", (event) => {
  remove(event.payload as string);
});

onMounted(async () => {
  try {
    const existing = await invoke<PendingConflicts[]>("fetch_file_conflicts");
    existing.forEach(add);
  } catch (e) {
    console.error("failed to fetch pending file conflicts", e);
  }
});
</script>
