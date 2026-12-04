import { computed, defineComponent, onMounted, ref, watch } from "vue";
import { useRoute } from "vue-router";
import { VuiAlert, VuiButton } from "vueui";
import { useSettingsStore } from "../../stores/settings";
import { toMessage, useSnaptransStore } from "../../stores/snaptrans";
import SettingsPanel from "../settings/SettingsPanel.vue";
import { snaptransSettingsAnchor } from "./settings-anchor";

export default defineComponent({
  components: { SettingsPanel, VuiAlert, VuiButton },
  setup() {
    const route = useRoute();
    const store = useSnaptransStore();
    const settings = useSettingsStore();
    const desktop = "__TAURI_INTERNALS__" in window;
    const checking = ref(false);
    const error = ref("");
    const granted = computed(() => store.permission?.granted);

    /** 手动重新读取系统权限和应用设置 */
    async function refresh(): Promise<void> {
      if (!desktop || checking.value) return;
      checking.value = true;
      error.value = "";
      try {
        await Promise.all([store.checkPermission(), settings.load()]);
      } catch (cause) {
        error.value = toMessage(cause, "读取录屏权限失败");
      } finally {
        checking.value = false;
      }
    }

    async function openSystemSettings(): Promise<void> {
      try {
        await store.openScreenSettings();
      } catch (cause) {
        error.value = toMessage(cause, "无法打开系统设置");
      }
    }

    function showSettings(): void {
      document.getElementById(snaptransSettingsAnchor)?.scrollIntoView({ block: "start" });
    }

    function focusSettings(hash: string): void {
      if (hash === `#${snaptransSettingsAnchor}`) showSettings();
    }

    watch(() => route.hash, focusSettings, { flush: "post" });
    onMounted(() => focusSettings(route.hash));

    return { checking, desktop, error, granted, openSystemSettings, refresh, snaptransSettingsAnchor };
  },
});
