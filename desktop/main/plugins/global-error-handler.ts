// The safety net under reportFailure (composables/report-failure.ts): anything nobody caught - an error thrown
// in a component or handler, or a rejected promise nothing awaited (an
// invoke without a try) - is shown rather than lost in the console.
export default defineNuxtPlugin((nuxtApp) => {
  nuxtApp.hook("vue:error", (error) => {
    nuxtApp.runWithContext(() => reportFailure("Something went wrong", error));
  });

  window.addEventListener("unhandledrejection", (event) => {
    nuxtApp.runWithContext(() =>
      reportFailure("Something went wrong", event.reason),
    );
  });
});
