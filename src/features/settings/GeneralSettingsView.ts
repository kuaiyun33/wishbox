import { storeToRefs } from "pinia";
import { defineComponent } from "vue";
import { VuiAlert, VuiButton, VuiSkeleton, VuiSwitch } from "vueui";
import { toMessage, useSettingsStore } from "../../stores/settings";
import type { GeneralSettingsAction } from "../../stores/settings";
import type { GeneralSettings } from "../../types/settings";
import { notify } from "../../utils/notify";
import SettingsGroup from "./SettingsGroup.vue";
import SettingsRow from "./SettingsRow.vue";

type SettingKey = keyof GeneralSettings;

/** 系统启动和桌面入口；总是以原生服务实际读回的值为准。 */
const options = [
  { key: "showMenuBarIcon", label: "显示菜单栏图标", dependsOnDock: false },
  { key: "hideDock", label: "始终隐藏 Dock 图标", dependsOnDock: false },
  { key: "hideDockOnClose", label: "关窗后隐藏 Dock 图标", dependsOnDock: true },
  { key: "hideDockOnLogin", label: "开机自启不显示 Dock 图标和主窗口", dependsOnDock: true },
  { key: "showHomeOnLaunch", label: "手动启动时显示主窗口", dependsOnDock: false },
] satisfies { key: SettingKey; label: string; dependsOnDock: boolean }[];

export default defineComponent({
  components: { SettingsGroup, SettingsRow, VuiAlert, VuiButton, VuiSkeleton, VuiSwitch },
  setup() {
    const store = useSettingsStore();
    const { snapshot, loading, error, generalPending: pending } = storeToRefs(store);
    const desktop = "__TAURI_INTERNALS__" in window;

    async function save(key: GeneralSettingsAction, enabled = false): Promise<void> {
      try {
        await store.saveGeneral(key, enabled);
      } catch (cause) {
        notify.error(toMessage(cause, "无法修改系统设置"));
      }
    }

    return { desktop, error, loading, options, pending, save, snapshot };
  },
});
