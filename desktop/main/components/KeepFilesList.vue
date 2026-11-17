<template>
  <div class="space-y-4">
    <div
      class="max-h-80 overflow-y-auto rounded-lg bg-zinc-950 ring-1 ring-zinc-800"
    >
      <div
        class="sticky top-0 z-10 flex items-center gap-3 border-b border-zinc-800 bg-zinc-950 px-3.5 py-2.5 text-xs font-semibold uppercase tracking-wider text-zinc-400"
      >
        <label class="flex cursor-pointer items-center gap-2.5">
          <input
            type="checkbox"
            :checked="allKept"
            :indeterminate="!allKept && keptCount > 0"
            class="size-4 accent-blue-600"
            @change="setAll(!allKept)"
          />
          Keep
        </label>
        <span>File</span>
        <span class="ml-auto">If not kept</span>
      </div>
      <ul class="divide-y divide-zinc-800/70">
        <li v-for="file in files" :key="file.path">
          <label
            :class="[
              'flex cursor-pointer items-center gap-3.5 px-3.5 py-2.5',
              keep[file.path] ? '' : tone.row,
            ]"
          >
            <input
              v-model="keep[file.path]"
              type="checkbox"
              :aria-label="`Keep ${file.path}`"
              class="mr-5 size-4 shrink-0 accent-blue-600"
            />
            <span class="flex min-w-0 flex-1 flex-col gap-0.5">
              <span
                class="truncate font-mono text-[13px] text-zinc-200"
                :title="file.path"
                >{{ file.path }}</span
              >
              <span class="text-xs text-zinc-400">{{ describe(file) }}</span>
            </span>
            <span
              :class="[
                'shrink-0 rounded-md px-2 py-0.5 text-xs font-medium',
                keep[file.path] ? 'bg-zinc-900 text-zinc-400' : tone.tag,
              ]"
              >{{
                keep[file.path] ? keptLabel : (file.droppedLabel ?? droppedLabel)
              }}</span
            >
          </label>
        </li>
      </ul>
    </div>

    <div class="flex flex-wrap items-center gap-2">
      <button
        type="button"
        class="rounded-md bg-zinc-800 px-3 py-1.5 text-sm font-semibold text-zinc-100 hover:bg-zinc-700"
        @click="setAll(true)"
      >
        Keep all
      </button>
      <button
        type="button"
        class="rounded-md bg-zinc-800 px-3 py-1.5 text-sm font-semibold text-zinc-100 hover:bg-zinc-700"
        @click="setAll(false)"
      >
        {{ dropAllLabel }}
      </button>
      <span class="ml-auto text-sm text-zinc-400">
        Keeping <strong class="text-zinc-100">{{ keptCount }}</strong> ·
        {{ droppingWord }}
        <strong class="text-zinc-100">{{ files.length - keptCount }}</strong>
      </span>
    </div>
  </div>
</template>

<script setup lang="ts">
import { formatKilobytes } from "~/composables/downloads";

export type KeepFile = {
  path: string;
  // Shown before the size and age, e.g. why the file is listed.
  note?: string;
  size?: number | null;
  modifiedMs?: number | null;
  // Overrides `droppedLabel` for this file.
  droppedLabel?: string;
};

const props = defineProps<{
  files: KeepFile[];
  keptLabel: string;
  droppedLabel: string;
  dropAllLabel: string;
  droppingWord: string;
  danger?: boolean;
}>();

// Path -> keep it. A file missing from here counts as not kept, so the
// parent seeds every path with `true`: nothing is lost by default.
const keep = defineModel<Record<string, boolean>>({ required: true });

const keptCount = computed(
  () => props.files.filter((f) => keep.value[f.path]).length,
);
const allKept = computed(() => keptCount.value === props.files.length);

const tone = computed(() =>
  props.danger
    ? { row: "bg-red-600/5", tag: "bg-red-600/20 text-red-300" }
    : { row: "bg-blue-600/5", tag: "bg-blue-600/20 text-blue-300" },
);

function setAll(value: boolean) {
  const next: Record<string, boolean> = {};
  for (const file of props.files) next[file.path] = value;
  keep.value = next;
}

const relative = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });
const steps: Array<[Intl.RelativeTimeFormatUnit, number]> = [
  ["year", 365 * 24 * 3600e3],
  ["month", 30 * 24 * 3600e3],
  ["week", 7 * 24 * 3600e3],
  ["day", 24 * 3600e3],
  ["hour", 3600e3],
  ["minute", 60e3],
];

function age(ms: number) {
  const diff = ms - Date.now();
  for (const [unit, size] of steps) {
    if (Math.abs(diff) >= size) return relative.format(Math.round(diff / size), unit);
  }
  return "just now";
}

function describe(file: KeepFile) {
  const parts: string[] = [];
  if (file.note) parts.push(file.note);
  if (file.modifiedMs != null) parts.push(`Changed ${age(file.modifiedMs)}`);
  if (file.size != null) parts.push(`${formatKilobytes(file.size / 1000)}B`);
  return parts.join(" · ");
}
</script>
