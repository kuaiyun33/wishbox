import { invoke } from "@tauri-apps/api/core";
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
    const starting = ref(false);
    const error = ref("");
    const granted = computed(() => store.permission?.granted);
    const needsPermission = computed(() => granted.value === false);

    /** 从截图翻译页启动内建框选。 */
    async function beginCapture(): Promise<void> {
      if (!desktop || starting.value) return;
      starting.value = true;
      error.value = "";
      try {
        await invoke("snaptrans_begin_capture");
      } catch (cause) {
        error.value = toMessage(cause, "无法开始截图翻译");
      } finally {
        starting.value = false;
      }
    }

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

    return {
      beginCapture, checking, desktop, error, needsPermission, openSystemSettings,
      refresh, snaptransSettingsAnchor, starting,
    };
  },
});
