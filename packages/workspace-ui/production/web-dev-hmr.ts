// A development-only observable for the browser hot-update check.
export function applyHotProbe() {
  document.documentElement.dataset.webdevHotProbe = "baseline";
}
applyHotProbe();
if (import.meta.hot) import.meta.hot.accept(module => module?.applyHotProbe());
