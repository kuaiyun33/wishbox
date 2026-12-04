import { ChevronLeft, ChevronRight, Moon, Settings2, Sun } from "@lucide/vue";
import { defineComponent, onBeforeUnmount, onMounted, ref } from "vue";
import { RouterLink, RouterView } from "vue-router";
import { VuiButton, VuiSwitch } from "vueui";
import { useSnaptransEvents } from "../composables/useSnaptransEvents";
import { tools } from "../features/registry";
import { toMessage, useSettingsStore } from "../stores/settings";
import { useSnaptransStore } from "../stores/snaptrans";
import { useThemeStore } from "../stores/theme";
import { notify } from "../utils/notify";

const sidebarKey = "wishbox.sidebar.folded";

export default defineComponent({
  components: { ChevronLeft, ChevronRight, Moon, RouterLink, RouterView, Settings2, Sun, VuiButton, VuiSwitch },
  setup() {
    const theme = useThemeStore();
    const folded = ref(localStorage.getItem(sidebarKey) === "true");
    const desktop = "__TAURI_INTERNALS__" in window;

    if (desktop) {
      useSnaptransEvents();
      const settings = useSettingsStore();
      const snaptrans = useSnaptransStore();

      /** 仅在主窗口挂载、回到应用时同步系统状态；路由切换复用读回 */
      function refreshSystemState(): void {
        void settings.listenChanges().catch((cause: unknown) => {
          notify.warning(toMessage(cause, "无法监听设置变更"));
        }).then(() => settings.load());
        void snaptrans.checkPermission().catch((cause: unknown) => {
          notify.warning(toMessage(cause, "读取录屏权限失败"));
        });
      }

      onMounted(() => {
        refreshSystemState();
        window.addEventListener("focus", refreshSystemState);
      });
      onBeforeUnmount(() => window.removeEventListener("focus", refreshSystemState));
    }

    function toggleSidebar(): void {
      folded.value = !folded.value;
      localStorage.setItem(sidebarKey, String(folded.value));
    }

    return { tools, desktop, folded, theme, toggleSidebar };
  },
});
