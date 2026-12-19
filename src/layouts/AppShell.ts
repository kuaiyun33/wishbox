import { AlertTriangle, ChevronLeft, ChevronRight, Moon, Settings2, ShieldAlert, Sun, Volume2, VolumeX, X } from "@lucide/vue";
import { computed, defineComponent, onBeforeUnmount, onMounted, ref } from "vue";
import { RouterLink, RouterView, useRouter } from "vue-router";
import { installOverlayScrollbars, uninstallOverlayScrollbars, VuiButton, VuiSwitch } from "vueui";
import { useSnaptransEvents } from "../composables/useSnaptransEvents";
import { autoLoginPath, doubaoMediaPath, tools } from "../features/registry";
import { useAutoLoginStore } from "../stores/autoLogin";
import { useNearbyStore } from "../stores/nearby";
import { useDoubaoMediaStore } from "../stores/doubaoMedia";
import { toMessage, useSettingsStore } from "../stores/settings";
import { useSnaptransStore } from "../stores/snaptrans";
import { useThemeStore } from "../stores/theme";
import type { ActiveDoubaoAlert } from "../types/doubaoMedia";
import { notify } from "../utils/notify";

const sidebarKey = "wishbox.sidebar.folded";

function alertActionLabel(alert: ActiveDoubaoAlert): string {
  if (alert.alertType === "verification_required" && alert.sourceKind === "doubao_account") {
    return "打开前台验证";
  }
  if (alert.alertType === "login_required" && alert.sourceKind === "doubao_account") {
    return "扫码登录";
  }
  return "前往处理";
}

export default defineComponent({
  components: {
    AlertTriangle,
    ChevronLeft,
    ChevronRight,
    Moon,
    RouterLink,
    RouterView,
    Settings2,
    ShieldAlert,
    Sun,
    Volume2,
    VolumeX,
    VuiButton,
    VuiSwitch,
    X,
  },
  setup() {
    const router = useRouter();
    const theme = useThemeStore();
    const autoLogin = useAutoLoginStore();
    const doubaoMedia = useDoubaoMediaStore();
    const folded = ref(localStorage.getItem(sidebarKey) === "true");
    const desktop = "__TAURI_INTERNALS__" in window;
    const autoLoginPendingCount = computed(() => autoLogin.state.pending.length);
    const autoLoginRunning = computed(() => autoLogin.state.running);
    const activeDoubaoAlert = computed(() => doubaoMedia.alertState.active);
    const doubaoAnomalyCount = computed(() => doubaoMedia.alertState.totalAnomalyCount);
    const doubaoAnomalySeverity = computed(() => doubaoMedia.alertState.highestSeverity);
    const doubaoAnomalySummary = computed(() => doubaoMedia.alertState.summaryText);
    const doubaoAlertActionText = computed(() =>
      activeDoubaoAlert.value ? alertActionLabel(activeDoubaoAlert.value) : "前往处理",
    );

    // 只在主窗口启用 VueUI 悬浮滚动条，离开时释放浮层与监听。
    onMounted(installOverlayScrollbars);
    onBeforeUnmount(uninstallOverlayScrollbars);

    if (desktop) {
      useSnaptransEvents();
      const nearby = useNearbyStore();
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

      function handleWindowFocus(): void {
        refreshSystemState();
        // 打开或切回随心百宝窗口时自动关闭活跃异常警告与提示音，无需手动点击
        if (doubaoMedia.alertState.active) {
          void doubaoMedia.dismissAlert("app_opened:window_focus").catch(() => {});
        }
      }

      onMounted(() => {
        refreshSystemState();
        void nearby.start();
        window.addEventListener("focus", handleWindowFocus);
        void doubaoMedia.ensureAlertListening();
        void autoLogin.ensureListening(
          (request) => {
            notify.warning(`自动登录需要邮箱验证码：${request.email}`);
            if (router.currentRoute.value.path !== autoLoginPath) {
              void router.push(autoLoginPath);
            }
          },
          (job) => {
            if (router.currentRoute.value.path === autoLoginPath) return;
            if (job.status === "success") {
              notify.success(job.twofaReminder
                ? `${job.email} 首次登录成功，请前往 ChatGPT 安全设置手动更换 2FA`
                : `${job.email} 重新登录成功，账号凭据已更新`);
            } else if (job.status === "failed" && job.errorCode !== "cancelled") {
              notify.error(`${job.email} 重新登录失败：${job.error || job.message}`);
            }
          },
        );
        void autoLogin.reload(true).catch(() => {});
      });
      onBeforeUnmount(() => {
        window.removeEventListener("focus", handleWindowFocus);
        autoLogin.stopListening();
        doubaoMedia.stopAlertListening();
        nearby.stop();
      });
    }

    function toggleSidebar(): void {
      folded.value = !folded.value;
      localStorage.setItem(sidebarKey, String(folded.value));
    }

    async function dismissDoubaoAlert(): Promise<void> {
      try {
        await doubaoMedia.dismissAlert("manual");
      } catch (cause) {
        notify.warning(toMessage(cause, "关闭警告失败"));
      }
    }

    async function handleDoubaoAlertAction(): Promise<void> {
      const current = activeDoubaoAlert.value;
      if (!current) return;
      try {
        await doubaoMedia.dismissAlert("action_clicked");
        if (current.sourceKind === "ark_key") {
          doubaoMedia.activeTab = "keys";
        } else if (current.sourceKind === "doubao_account") {
          doubaoMedia.activeTab = "accounts";
        } else {
          doubaoMedia.activeTab = "overview";
        }
        if (router.currentRoute.value.path !== doubaoMediaPath) {
          await router.push(doubaoMediaPath);
        }
        if (current.sourceKind === "doubao_account" && current.alertType === "verification_required") {
          await doubaoMedia.showWorker(current.targetId);
          notify.info(`已在前台打开「${current.targetLabel}」窗口，请手动完成验证`);
        } else if (current.sourceKind === "doubao_account" && current.alertType === "login_required") {
          await doubaoMedia.loginWorker(current.targetId);
          notify.info(`已在前台打开「${current.targetLabel}」登录窗口，请扫码登录`);
        }
      } catch (cause) {
        notify.error(toMessage(cause, "处理异常操作失败"));
      }
    }

    return {
      tools,
      autoLoginPath,
      doubaoMediaPath,
      autoLoginPendingCount,
      autoLoginRunning,
      activeDoubaoAlert,
      doubaoAnomalyCount,
      doubaoAnomalySeverity,
      doubaoAnomalySummary,
      doubaoAlertActionText,
      desktop,
      folded,
      theme,
      toggleSidebar,
      dismissDoubaoAlert,
      handleDoubaoAlertAction,
    };
  },
});
