import { Globe2 } from "@lucide/vue";
import { computed, defineComponent } from "vue";
import { VuiAlert, VuiButton, VuiEmpty, VuiSkeleton, VuiStatus, VuiTag } from "vueui";
import SettingsGroup from "../settings/SettingsGroup.vue";
import type { BrowserApp } from "./types";
import { useBrowsers } from "./useBrowsers";

export default defineComponent({
  components: { Globe2, SettingsGroup, VuiAlert, VuiButton, VuiEmpty, VuiSkeleton, VuiStatus, VuiTag },
  setup() {
    const state = useBrowsers();

    /** 协议与文件各自标识；缺失或 HTML 角色冲突不显示为已设置 */
    const associations = computed(() => {
      const current = state.bindings.value;
      if (!current) return [];
      return [
        { name: "HTTPS", bundleId: current.httpsBundleId, color: "blue", icon: "v-lock-keyhole" },
        { name: "HTTP", bundleId: current.httpBundleId, color: "cyan", icon: "v-globe" },
        { name: "HTML", bundleId: current.htmlBundleId, color: "purple", icon: "v-code" },
      ].map(({ name, bundleId, color, icon }) => {
        const mismatch = name === "HTML" && current.htmlMismatch;
        return {
          name,
          value: mismatch ? "角色绑定不一致" : state.nameOf(bundleId),
          color: mismatch || !bundleId ? "orange" : color,
          icon: mismatch || !bundleId ? "status-warning" : icon,
        };
      });
    });
    const currentName = computed(() => {
      const id = state.bindings.value?.agreedBundleId;
      if (id) return state.nameOf(id);
      const current = state.bindings.value;
      return current && (current.httpsBundleId || current.httpBundleId || current.htmlBundleId || current.htmlMismatch)
        ? "绑定不一致"
        : "未设置";
    });
    const pendingName = computed(() => state.switching.value ? state.nameOf(state.switching.value) : "");

    function iconOf(browser: BrowserApp): string {
      return `data:image/png;base64,${browser.iconPngBase64}`;
    }

    return { ...state, associations, currentName, iconOf, pendingName };
  },
});
