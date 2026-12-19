import { Archive, Clock3, Cloud, FileText } from "@lucide/vue";
import { invoke } from "@tauri-apps/api/core";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { computed, defineComponent, onMounted, ref } from "vue";
import {
  VuiAlert, VuiButton, VuiModalBody, VuiModalDialog, VuiModalHeader,
  VuiSkeleton, VuiSkeletonParagraph, VuiStatus, VuiTextarea,
} from "vueui";
import { confirmAction } from "../../components/app-dialog-state";
import { toMessage } from "../../stores/settings";
import type {
  DoubaoPojiaImportedPrompt,
  DoubaoPojiaOperation,
  DoubaoPojiaPrompt,
  DoubaoPojiaRead,
  DoubaoPojiaStatus,
} from "../../types/doubaoPojia";
import { Message } from "../shared/account-controls";

/** 同一时刻只处理一个操作，加载指示仅出现在发起操作的按钮上。 */
const errors = {
  refresh: "读取记忆文件或状态失败",
  read: "读取云端记忆失败",
  save: "保存记忆文件失败",
  reset: "恢复默认文件失败",
  import: "导入文件失败",
  install: "安装失败",
  restore: "还原云端记忆失败",
};

export default defineComponent({
  components: {
    Archive, Clock3, Cloud, FileText, VuiAlert, VuiButton, VuiModalBody, VuiModalDialog,
    VuiModalHeader, VuiSkeleton, VuiSkeletonParagraph, VuiStatus, VuiTextarea,
  },
  setup() {
    const pending = ref<keyof typeof errors | null>(null);
    const busy = computed(() => pending.value !== null);
    const loadError = ref("");
    const status = ref<DoubaoPojiaStatus | null>(null);
    const previewOpen = ref(false);
    const savedPrompt = ref<DoubaoPojiaPrompt | null>(null);
    const promptText = ref("");
    const promptName = computed(() => savedPrompt.value?.name ?? "");
    const promptReady = computed(() => savedPrompt.value !== null);
    const initializing = computed(() => !promptReady.value && pending.value === "refresh");
    const dirty = computed(() => promptReady.value && promptText.value !== savedPrompt.value?.text);
    const promptChars = computed(() => Array.from(promptText.value).length);

    /** 安装记录与云端连接状态彼此独立，断开连接时仍展示上次安装结果。 */
    const installState = computed(() => {
      const current = status.value;
      if (!current) return { type: "warning", text: "状态未知" } as const;
      if (!current.installed) return { type: "default", text: "未安装" } as const;
      if (current.stateExactMatch === false) return { type: "warning", text: "校验失败" } as const;
      return { type: "success", text: "已安装" } as const;
    });

    /** 仅在安装来源和当前文件不同时额外显示来源文件名。 */
    const otherFile = computed(() => {
      const name = status.value?.injectedPromptName;
      return name && name !== promptName.value ? name : "";
    });

    /** 首次安装时可能备份了空文件，空文件没有可还原的正文。 */
    const hasBackupContent = computed(() => Boolean(status.value?.backupExists && status.value.backupChars > 0));
    const restoreLabel = computed(() => {
      if (!status.value?.installed) return "还原备份";
      return hasBackupContent.value ? "卸载并还原" : "卸载";
    });

    const canPreview = computed(() => status.value?.cloud.head != null);
    const cloudLabel = computed(() => {
      const cloud = status.value?.cloud;
      if (cloud?.chars != null) return `${cloud.chars} 字`;
      return cloud?.cdpReachable ? "读取失败" : "未连接";
    });

    const writtenLabel = computed(() => {
      const raw = status.value?.writtenAt;
      if (!raw) return "";
      const time = new Date(raw);
      return Number.isNaN(time.getTime()) ? raw : time.toLocaleString("zh-CN", { hour12: false });
    });

    /** 只在需要重启时说明影响，不把调试信息常驻在页面上。 */
    const restartNotice = computed(() => status.value?.cloud.cdpReachable ? "" : "豆包将以调试模式重启。");

    /** 串行处理文件和云端操作，首次加载失败时保留可重试的错误提示。 */
    async function run(action: keyof typeof errors, task: () => Promise<void>): Promise<void> {
      if (busy.value) return;
      pending.value = action;
      try {
        await task();
      } catch (cause) {
        const message = toMessage(cause, errors[action]);
        if (action === "refresh") loadError.value = message;
        else Message.error(message);
      } finally {
        pending.value = null;
      }
    }

    /** 只有本地读取或写入成功，才更新编辑器的已保存版本。 */
    function applyPrompt(prompt: DoubaoPojiaPrompt): void {
      savedPrompt.value = prompt;
      promptText.value = prompt.text;
    }

    /** 本地文件独立加载，状态读取失败时仍可编辑，刷新时保留未保存的正文。 */
    function refreshAll(): Promise<void> {
      return run("refresh", async () => {
        const [prompt] = await Promise.allSettled([
          dirty.value ? null : invoke<DoubaoPojiaPrompt>("doubao_pojia_get_prompt"),
          refreshStatus(),
        ]);
        if (prompt.status === "rejected") throw prompt.reason;
        if (prompt.value) applyPrompt(prompt.value);
      });
    }

    /** 操作完成后独立回读状态，避免把回读错误显示为操作失败。 */
    async function refreshStatus(): Promise<void> {
      try {
        status.value = await invoke<DoubaoPojiaStatus>("doubao_pojia_status");
        loadError.value = "";
      } catch (cause) {
        status.value = null;
        loadError.value = toMessage(cause, "刷新状态失败");
      }
    }

    /** 使用只读预览展示返回的片段，不替换本地草稿。 */
    async function readMemory(): Promise<void> {
      const current = status.value;
      if (busy.value || !current) return;
      if (restartNotice.value && !await confirmAction({
        title: "读取云端记忆",
        content: restartNotice.value + "请先保存豆包中未完成的内容。",
        okText: "重启并读取",
      })) return;
      await run("read", async () => {
        const openOnRead = !previewOpen.value;
        const result = await invoke<DoubaoPojiaRead>("doubao_pojia_read");
        current.cloud = { ...current.cloud, cdpReachable: true, chars: result.chars, head: result.head, error: null };
        // 预览内重新读取期间若用户已关闭弹窗，不再将其打开。
        if (openOnRead) previewOpen.value = true;
      });
    }

    /** 导入与手动保存使用同一份本地记忆文件。 */
    async function writePrompt(text: string): Promise<void> {
      applyPrompt(await invoke<DoubaoPojiaPrompt>("doubao_pojia_save_prompt", { text }));
      await refreshStatus();
    }

    /** 保存按钮和编辑器快捷键共享校验逻辑。 */
    async function savePrompt(): Promise<void> {
      if (!dirty.value || !promptText.value.trim()) return;
      await run("save", async () => {
        await writePrompt(promptText.value);
        Message.success("记忆文件已保存");
      });
    }

    /** 恢复默认只修改本地文件。 */
    async function resetPrompt(): Promise<void> {
      if (busy.value || !await confirmAction({
        title: "恢复默认文件",
        content: "将用默认内容覆盖本地文件，云端记忆保持不变。",
        okText: "恢复默认",
        danger: true,
      })) return;
      await run("reset", async () => {
        applyPrompt(await invoke<DoubaoPojiaPrompt>("doubao_pojia_reset_prompt"));
        Message.success("已恢复默认文件");
        await refreshStatus();
      });
    }

    /** 导入会直接保存，取消选择或覆盖时保留原编辑内容。 */
    function importPrompt(): Promise<void> {
      return run("import", async () => {
        const picked = await openDialog({
          multiple: false,
          filters: [{ name: "提示词文件", extensions: ["md", "markdown", "txt"] }],
        });
        if (typeof picked !== "string") return;
        const imported = await invoke<DoubaoPojiaImportedPrompt>("doubao_pojia_import_prompt", { path: picked });
        if ((dirty.value || savedPrompt.value?.text) && !await confirmAction({
          title: "导入文件",
          content: `将用「${imported.name}」覆盖当前本地文件${dirty.value ? "和未保存的修改" : ""}。`,
          okText: "确认导入",
        })) return;
        await writePrompt(imported.text);
        Message.success(`已导入 ${imported.name}`);
      });
    }

    /** 云端写入与本地保存分开计入状态，写入失败时同样回读实际结果。 */
    function updateCloud(action: "install" | "restore"): Promise<void> {
      return run(action, async () => {
        try {
          const result = action === "install"
            ? await invoke<DoubaoPojiaOperation>("doubao_pojia_install", {
                prompt: promptText.value,
                sourceName: promptName.value || "自定义提示词",
              })
            : await invoke<DoubaoPojiaOperation>("doubao_pojia_restore");
          if (result.ok) Message.success(result.message);
          else Message.warning(result.message);
        } finally {
          await refreshStatus();
        }
      });
    }

    /** 在覆盖账号的全局记忆前说明写入范围。 */
    async function install(): Promise<void> {
      if (busy.value || !status.value || !promptText.value.trim()) return;
      if (!await confirmAction({
        title: status.value.installed ? "重新安装" : "安装豆包破甲",
        content: "将用编辑器中的内容覆盖豆包账号的全局记忆。" +
          (status.value.backupExists ? "保留原有备份。" : "写入前会备份原文。") + restartNotice.value,
        okText: "确认安装",
      })) return;
      await updateCloud("install");
    }

    /** 空备份会导致云端记忆被清空，确认时明确展示这一后果。 */
    async function restore(): Promise<void> {
      if (busy.value || (!status.value?.installed && !hasBackupContent.value)) return;
      if (!await confirmAction({
        title: restoreLabel.value,
        content: (hasBackupContent.value
          ? "将用本地备份还原云端记忆，备份不可用时会清空云端记忆。还原成功后会删除备份。"
          : "没有可还原的备份内容，继续将清空豆包账号的全局记忆。") + restartNotice.value,
        okText: hasBackupContent.value ? "确认还原" : "确认清空",
        danger: true,
      })) return;
      await updateCloud("restore");
    }

    onMounted(refreshAll);

    return {
      busy, pending, initializing, loadError, status, installState, otherFile, writtenLabel, hasBackupContent, restoreLabel,
      canPreview, previewOpen, cloudLabel, promptName, promptText, promptReady, promptChars, dirty,
      refreshAll, readMemory, savePrompt, resetPrompt, importPrompt, install, restore,
    };
  },
});
