import { storeToRefs } from "pinia";
import { defineComponent, ref, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import { VuiAlert, VuiButton, VuiSkeleton, VuiSwitch, VuiTabs } from "vueui";
import { toMessage, useSettingsStore } from "../../stores/settings";
import type { GeneralSettingsAction } from "../../stores/settings";
import type { GeneralSettings } from "../../types/settings";
import { notify } from "../../utils/notify";
import ModelPricingManager from "../pricing/ModelPricingManager.vue";
import BackupSettingsView from "./BackupSettingsView.vue";
import SettingsGroup from "./SettingsGroup.vue";
import SettingsRow from "./SettingsRow.vue";

type SettingKey = keyof GeneralSettings;
type SettingsTab = "general" | "pricing" | "backup";

/** 系统启动和桌面入口；总是以原生服务实际读回的值为准。 */
const options = [
  { key: "showMenuBarIcon", label: "显示菜单栏图标", dependsOnDock: false },
  { key: "hideDock", label: "始终隐藏 Dock 图标", dependsOnDock: false },
  { key: "hideDockOnClose", label: "关窗后隐藏 Dock 图标", dependsOnDock: true },
  { key: "hideDockOnLogin", label: "开机自启不显示 Dock 图标和主窗口", dependsOnDock: true },
  { key: "showHomeOnLaunch", label: "手动启动时显示主窗口", dependsOnDock: false },
] satisfies { key: SettingKey; label: string; dependsOnDock: boolean }[];

const tabOptions = [
  { value: "general", label: "通用设置" },
  { value: "pricing", label: "模型定价" },
  { value: "backup", label: "数据备份" },
];

/** 路由参数缺省或无效时显示通用设置。 */
function resolveTab(value: unknown): SettingsTab {
  return value === "pricing" || value === "backup" ? value : "general";
}

export default defineComponent({
  components: { BackupSettingsView, ModelPricingManager, SettingsGroup, SettingsRow, VuiAlert, VuiButton, VuiSkeleton, VuiSwitch, VuiTabs },
  setup() {
    const route = useRoute();
    const router = useRouter();
    const store = useSettingsStore();
    const { snapshot, loading, error, generalPending: pending } = storeToRefs(store);
    const desktop = "__TAURI_INTERNALS__" in window;

    const activeTab = ref<SettingsTab>(resolveTab(route.query.tab));

    watch(
      () => route.query.tab,
      (tab) => {
        activeTab.value = resolveTab(tab);
      },
    );

    function handleTabChange(next: string): void {
      const target = resolveTab(next);
      activeTab.value = target;
      const query = { ...route.query, tab: target === "general" ? undefined : target };
      void router.replace({ query });
    }

    async function save(key: GeneralSettingsAction, enabled = false): Promise<void> {
      try {
        await store.saveGeneral(key, enabled);
      } catch (cause) {
        notify.error(toMessage(cause, "无法修改系统设置"));
      }
    }

    return { activeTab, desktop, error, handleTabChange, loading, options, pending, save, snapshot, tabOptions };
  },
});
