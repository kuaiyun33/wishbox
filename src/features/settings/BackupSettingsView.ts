import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open } from "@tauri-apps/plugin-dialog";
import { computed, defineComponent, onMounted, onUnmounted, ref } from "vue";
import { VuiAlert, VuiButton, VuiSkeleton, VuiSwitch, VuiTimePicker } from "vueui";
import { toMessage } from "../../stores/settings";
import { notify } from "../../utils/notify";
import SettingsGroup from "./SettingsGroup.vue";
import SettingsRow from "./SettingsRow.vue";

/** 后端返回的偏好与上次运行结果。 */
interface BackupSnapshot {
  enabled: boolean;
  time: string;
  directory: string;
  usesDefaultDirectory: boolean;
  running: boolean;
  lastSuccess: { path: string; finishedAt: string } | null;
  lastError: string | null;
}

/** 后端每次只更新指定字段；目录传 null 时恢复默认值。 */
type BackupChange =
  | { key: "enabled"; value: boolean }
  | { key: "time"; value: string }
  | { key: "directory"; value: string | null };

const backupTimeFormat = new Intl.DateTimeFormat("zh-CN", {
  dateStyle: "medium",
  timeStyle: "short",
});

export default defineComponent({
  components: { SettingsGroup, SettingsRow, VuiAlert, VuiButton, VuiSkeleton, VuiSwitch, VuiTimePicker },
  setup() {
    const snapshot = ref<BackupSnapshot | null>(null);
    const pending = ref<"settings" | "backup" | null>(null);
    const loadError = ref("");
    const loading = ref(true);
    const busy = computed(() => pending.value !== null || snapshot.value?.running === true);
    const lastBackupTime = computed(() => {
      const last = snapshot.value?.lastSuccess;
      return last ? backupTimeFormat.format(new Date(last.finishedAt)) : "";
    });
    let readSequence = 0;
    let mounted = false;
    let unlisten: UnlistenFn | undefined;

    /** 只采用最新一次读取，含后台任务开始和完成时触发的刷新。 */
    async function refresh(): Promise<void> {
      const sequence = ++readSequence;
      try {
        const next = await invoke<BackupSnapshot>("backup_status");
        if (mounted && sequence === readSequence) {
          snapshot.value = next;
          loadError.value = "";
        }
      } catch (cause) {
        if (mounted && sequence === readSequence) loadError.value = toMessage(cause, "读取备份设置失败");
      } finally {
        if (mounted && sequence === readSequence) loading.value = false;
      }
    }

    onMounted(async () => {
      mounted = true;
      try {
        const stop = await listen("backup://changed", () => void refresh());
        if (mounted) unlisten = stop;
        else stop();
      } catch (cause) {
        if (mounted) notify.error(toMessage(cause, "无法监听备份状态"));
      }
      if (mounted) await refresh();
    });

    onUnmounted(() => {
      mounted = false;
      unlisten?.();
    });

    /** 操作期间禁用配置控件，完成后按后端的实际状态刷新。 */
    async function perform(action: "settings" | "backup", task: () => Promise<void>): Promise<void> {
      if (busy.value) return;
      pending.value = action;
      try {
        await task();
      } catch (cause) {
        if (mounted) notify.error(toMessage(cause, action === "backup" ? "备份失败" : "保存备份设置失败"));
      } finally {
        if (mounted) await refresh();
        pending.value = null;
      }
    }

    function save(change: BackupChange): Promise<void> {
      return perform("settings", () => invoke("backup_update", { change }));
    }

    function saveTime(_time: unknown, value?: string): void {
      if (value && value !== snapshot.value?.time) void save({ key: "time", value });
    }

    function chooseDirectory(): Promise<void> {
      return perform("settings", async () => {
        const selected = await open({
          title: "选择备份文件夹",
          defaultPath: snapshot.value?.directory,
          directory: true,
          multiple: false,
          canCreateDirectories: true,
        });
        if (selected) await invoke("backup_update", { change: { key: "directory", value: selected } });
      });
    }

    function backupNow(): Promise<void> {
      return perform("backup", () => invoke("backup_now"));
    }

    return { backupNow, busy, chooseDirectory, lastBackupTime, loadError, loading, pending, save, saveTime, snapshot };
  },
});
