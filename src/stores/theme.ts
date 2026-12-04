import { defineStore } from "pinia";
import { ref } from "vue";
import { configure } from "vueui";

const key = "wishbox.appearance";

/** 明暗模式在独立 WebView 之间通过浏览器存储事件同步。 */
export const useThemeStore = defineStore("theme", () => {
  const dark = ref(false);

  function apply(value: boolean): void {
    dark.value = value;
    document.documentElement.dataset.appearance = value ? "dark" : "light";
    document.documentElement.style.colorScheme = value ? "dark" : "light";
    configure({ theme: { colorMode: value ? "dark" : "light" } });
  }

  function install(): void {
    const system = window.matchMedia("(prefers-color-scheme: dark)");
    function sync(): void {
      const saved = localStorage.getItem(key);
      apply(saved === null ? system.matches : saved === "dark");
    }
    sync();
    system.addEventListener("change", sync);
    window.addEventListener("storage", (event) => {
      if (event.key === key) sync();
    });
  }

  function setDark(value: boolean): void {
    localStorage.setItem(key, value ? "dark" : "light");
    apply(value);
  }

  return { dark, install, setDark };
});
