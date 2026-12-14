<template>
  <div class="border-b border-zinc-700 py-5">
    <h3 class="text-base font-semibold font-display leading-6 text-zinc-100">
      Interface
    </h3>
  </div>

  <div class="mt-5 space-y-8">
    <div class="flex flex-col gap-y-2">
      <div class="flex flex-row items-center justify-between">
        <h3 class="text-sm font-medium leading-6 text-zinc-100">UI Scale</h3>
        <span class="text-sm text-zinc-400">{{ Math.round(uiScale * 100) }}%</span>
      </div>
      <p class="text-sm leading-6 text-zinc-400">
        Scales the size of Drop's interface. If things look too small (e.g.
        on a 4K display without OS-level display scaling configured) or too
        large, adjust this instead.
      </p>
      <input
        type="range"
        min="0.75"
        max="3"
        step="0.05"
        :value="uiScale"
        @input="onScaleInput"
        @change="onScaleChange"
        class="w-full accent-blue-600"
      />
    </div>
  </div>
</template>

<script setup lang="ts">
import type { Settings } from "~/types";

const uiScale = ref<number>(1);

invokeWithTimeout<Settings>("fetch_settings").then((settings) => {
  uiScale.value = settings.uiScale;
});

// Reapplies main.scss's root font-size whenever uiScale changes (live
// preview while dragging the slider below) or the viewport changes.
useLiveUiScale(uiScale);

function onScaleInput(event: Event) {
  uiScale.value = Number((event.target as HTMLInputElement).value);
}

async function onScaleChange() {
  try {
    await invokeWithTimeout("update_settings", {
      newSettings: { uiScale: uiScale.value },
    });
  } catch (error) {
    console.error("Failed to update UI scale setting:", error);
  }
}
</script>
